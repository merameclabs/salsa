// Band-limited resampling to 48 kHz in the net worker (AAC passthrough): a host's AAC decodes at its
// own rate (Windows' is 44.1 kHz), and the worklet plays 48 kHz. The adapter's resampler
// (`crates/salsa-adapter/src/rdp/resample.rs`), ported: a polyphase windowed sinc, `HALF` taps a
// side, Kaiser-windowed, never linear interpolation. Each rate is an upsampling to 48 kHz by a
// ratio L/M in lowest terms; the filter keeps 95% of the input's Nyquist, and its state carries
// across blocks, so a block boundary makes no click.

/** Taps on each side of a phase's centre: 32 taps a phase. */
export const HALF = 16;
/** The output rate. */
export const OUT_RATE = 48_000;
/** The pass band, a fraction of the input's Nyquist. */
const CUTOFF = 0.95;
/** Kaiser's β: about 80 dB of stop band. */
const BETA = 8.0;

function gcd(a: number, b: number): number {
  return b === 0 ? a : gcd(b, a % b);
}

/** The modified Bessel function of the first kind, order 0 (Kaiser's window). */
function besselI0(x: number): number {
  let sum = 1;
  let term = 1;
  for (let k = 1; term > sum * 1e-12; k++) {
    term *= (x / (2 * k)) ** 2;
    sum += term;
  }
  return sum;
}

/** A stereo resampler from one rate (1–48,000 Hz) to 48 kHz. */
export class Resampler {
  readonly rate: number;
  readonly #l: number;
  readonly #m: number;
  /** `l` phases of `2 × HALF` taps each, phase-major. */
  readonly #table: Float32Array;
  /** Input frames not yet past every output that needs them, the oldest first: left, then right. */
  #left: number[];
  #right: number[];
  /** The input frame the next output is at, and how far past it, in `1/l` of a frame. */
  #at = HALF;
  #phase = 0;

  constructor(rate: number) {
    if (!(rate > 0 && rate <= OUT_RATE && Number.isInteger(rate))) throw new RangeError(`${rate} Hz isn't an input rate`);
    this.rate = rate;
    const g = gcd(OUT_RATE, rate);
    this.#l = OUT_RATE / g;
    this.#m = rate / g;
    const taps = 2 * HALF;
    this.#table = new Float32Array(this.#l * taps);
    const i0Beta = besselI0(BETA);
    for (let p = 0; p < this.#l; p++) {
      const row = this.#table.subarray(p * taps, (p + 1) * taps);
      let sum = 0;
      for (let j = 0; j < taps; j++) {
        // Tap j weighs input frame `at − HALF + 1 + j`, at this distance from the output.
        const d = HALF - 1 - j + p / this.#l;
        const x = CUTOFF * d;
        const sinc = Math.abs(x) < 1e-12 ? 1 : Math.sin(Math.PI * x) / (Math.PI * x);
        const r = d / HALF;
        const window = Math.abs(r) >= 1 ? 0 : besselI0(BETA * Math.sqrt(1 - r * r)) / i0Beta;
        const h = CUTOFF * sinc * window;
        row[j] = h;
        sum += h;
      }
      // Each phase passes DC at unit gain.
      for (let j = 0; j < taps; j++) row[j] = row[j]! / sum;
    }
    // Silence before the first frame: the first output is at it.
    this.#left = new Array<number>(HALF).fill(0);
    this.#right = new Array<number>(HALF).fill(0);
  }

  /** Adds planar stereo input (`n` left samples, then `n` right) and returns the output it
   * completes, planar stereo at 48 kHz. */
  process(samples: Float32Array): Float32Array {
    const n = samples.length / 2;
    for (let i = 0; i < n; i++) {
      this.#left.push(samples[i]!);
      this.#right.push(samples[n + i]!);
    }
    const taps = 2 * HALF;
    const left: number[] = [];
    const right: number[] = [];
    while (this.#at + HALF < this.#left.length) {
      const base = this.#phase * taps;
      const from = this.#at + 1 - HALF;
      let l = 0;
      let r = 0;
      for (let j = 0; j < taps; j++) {
        const h = this.#table[base + j]!;
        l += h * this.#left[from + j]!;
        r += h * this.#right[from + j]!;
      }
      left.push(l);
      right.push(r);
      this.#phase += this.#m;
      this.#at += Math.floor(this.#phase / this.#l);
      this.#phase %= this.#l;
    }
    // Drop what no later output needs.
    const done = this.#at + 1 - HALF;
    if (done > 0) {
      this.#left.splice(0, done);
      this.#right.splice(0, done);
      this.#at -= done;
    }
    const out = new Float32Array(2 * left.length);
    out.set(left, 0);
    out.set(right, left.length);
    return out;
  }
}
