// The forensic replay's sound above 1×: a recording's
// decoded frames, time-stretched in the worklet to the playback speed with their pitch kept (WSOLA),
// in 20 ms frames for its jitter buffer.
//
// - **Grains:** 20 ms (`GRAIN`) of input under a Hann window, overlapped by half in the output: one
//   every 10 ms (`HOP`) of output, taken every `HOP × speed` of input. The windows sum to one, so a
//   steady sound keeps its level.
// - **Each grain's place** is sought within ±5 ms (`SEEK`) of its nominal one, where its start is
//   most like the natural continuation of the grain before (normalised cross-correlation, on the
//   two channels' mean): a tone or a voice goes on in phase rather than beating where grains meet.
//   The nominal places don't move, so the output never drifts from `input / speed`.
// - **Output** goes in whole 20 ms frames (planar stereo), as each is complete: about 20 ms behind
//   the input it plays, and 25 ms / speed more for the grain and its search.
// - **The feed** (`StretchFeed`) numbers the output frames from the `begin`, each arriving when the
//   input frame that completed it did, so the buffer's jitter is the input's. A missing seq or a gap
//   is 20 ms of quiet in the input, which keeps the sound in step with the position; a jump of over
//   a second (or back) starts the stretch again.

import { FRAME, RATE } from './jitter.ts';

/** A grain's length, in samples a channel. */
export const GRAIN = 960;
/** The output's hop between grains: half a grain. */
export const HOP = GRAIN / 2;
/** How far either side of its nominal place a grain is sought. */
export const SEEK = 240;
/** Missing frames up to this many are quiet in a stretch; more start it again. */
const GAP_FRAMES = 50;

/** A periodic Hann window: shifted by half its length, two sum to one. */
const WINDOW = Float32Array.from({ length: GRAIN }, (_, i) => 0.5 - 0.5 * Math.cos((2 * Math.PI * i) / GRAIN));

/** One channel's input, grown as frames come and cut from the front as grains pass it. */
class Input {
  data = new Float32Array(4 * GRAIN);
  /** Samples held. */
  length = 0;

  push(samples: Float32Array): void {
    if (this.length + samples.length > this.data.length) {
      const grown = new Float32Array(Math.max(2 * this.data.length, this.length + samples.length));
      grown.set(this.data.subarray(0, this.length));
      this.data = grown;
    }
    this.data.set(samples, this.length);
    this.length += samples.length;
  }

  drop(n: number): void {
    this.data.copyWithin(0, n, this.length);
    this.length -= n;
  }
}

export class Stretch {
  readonly speed: number;
  readonly #left = new Input();
  readonly #right = new Input();
  /** The input's first held sample, as a sample count from the start. */
  #base = 0;
  /** The next grain's nominal place in the input. */
  #nominal = 0;
  /** The last grain's place, or null before the first. */
  #previous: number | null = null;
  /** The output not yet final: the last grain's second half, then the next's. */
  readonly #accLeft = new Float32Array(GRAIN);
  readonly #accRight = new Float32Array(GRAIN);
  /** The frame being filled, planar: left in the first half, right in the second. */
  #frame = new Float32Array(2 * FRAME);
  #filled = 0;

  constructor(speed: number) {
    this.speed = speed;
  }

  /** One decoded frame (planar stereo, any length): the output frames it completed. */
  push(planar: Float32Array): Float32Array[] {
    const n = planar.length / 2;
    this.#left.push(planar.subarray(0, n));
    this.#right.push(planar.subarray(n));
    const out: Float32Array[] = [];
    const hopIn = HOP * this.speed;
    // A grain needs its whole sought range in hand.
    while (this.#nominal + SEEK + GRAIN <= this.#base + this.#left.length) {
      const at = this.#place();
      this.#grain(at, out);
      this.#previous = at;
      this.#nominal += hopIn;
      // What no later grain or search reads goes.
      const keep = Math.min(this.#nominal - SEEK, at + HOP) - this.#base;
      if (keep > 0) {
        this.#left.drop(keep);
        this.#right.drop(keep);
        this.#base += keep;
      }
    }
    return out;
  }

  /** The place for the next grain: its nominal one, moved within ±SEEK to where its start best
   * continues the grain before. */
  #place(): number {
    const prev = this.#previous;
    if (prev === null) return this.#nominal;
    const l = this.#left.data;
    const r = this.#right.data;
    // The natural continuation: the input after the previous grain's first half.
    const want = prev + HOP - this.#base;
    const lo = Math.max(this.#nominal - SEEK, this.#base, prev + 1);
    const hi = this.#nominal + SEEK;
    let best = this.#nominal;
    let bestScore = Number.NEGATIVE_INFINITY;
    let wantEnergy = 0;
    for (let i = 0; i < HOP; i += 2) {
      const w = l[want + i]! + r[want + i]!;
      wantEnergy += w * w;
    }
    // A quiet continuation has nothing to match: the nominal place.
    if (wantEnergy < 1e-6) return Math.max(this.#nominal, lo);
    for (let at = lo; at <= hi; at += 2) {
      const c = at - this.#base;
      let dot = 0;
      let energy = 0;
      for (let i = 0; i < HOP; i += 2) {
        const x = l[c + i]! + r[c + i]!;
        dot += x * (l[want + i]! + r[want + i]!);
        energy += x * x;
      }
      const score = energy > 1e-9 ? dot / Math.sqrt(energy) : 0;
      if (score > bestScore) {
        bestScore = score;
        best = at;
      }
    }
    return best;
  }

  /** The grain at `at`, windowed, added to the output; its first hop is final. */
  #grain(at: number, out: Float32Array[]): void {
    const c = at - this.#base;
    const l = this.#left.data;
    const r = this.#right.data;
    const al = this.#accLeft;
    const ar = this.#accRight;
    for (let i = 0; i < GRAIN; i++) {
      al[i]! += l[c + i]! * WINDOW[i]!;
      ar[i]! += r[c + i]! * WINDOW[i]!;
    }
    this.#emit(al.subarray(0, HOP), ar.subarray(0, HOP), out);
    al.copyWithin(0, HOP);
    ar.copyWithin(0, HOP);
    al.fill(0, GRAIN - HOP);
    ar.fill(0, GRAIN - HOP);
  }

  /** Final samples into the frame being filled; each frame filled goes out. */
  #emit(left: Float32Array, right: Float32Array, out: Float32Array[]): void {
    let from = 0;
    while (from < left.length) {
      const take = Math.min(left.length - from, FRAME - this.#filled);
      this.#frame.set(left.subarray(from, from + take), this.#filled);
      this.#frame.set(right.subarray(from, from + take), FRAME + this.#filled);
      this.#filled += take;
      from += take;
      if (this.#filled === FRAME) {
        out.push(this.#frame);
        this.#frame = new Float32Array(2 * FRAME);
        this.#filled = 0;
      }
    }
  }
}

/** Where a feed's frames go: the jitter buffer's `push`. */
export type PushFrame = (samples: Float32Array, seq: number, arrival: number) => void;

export class StretchFeed {
  readonly speed: number;
  #stretch: Stretch;
  #lastSeq: number | null = null;
  #outSeq = 0;
  #arrival = 0;

  constructor(speed: number) {
    this.speed = speed;
    this.#stretch = new Stretch(speed);
  }

  /** A decoded frame (planar stereo) with its seq and arrival. */
  frame(seq: number, samples: Float32Array, arrival: number, push: PushFrame): void {
    this.#arrival = arrival;
    this.#input(seq, samples, push);
  }

  /** A frame that won't play: 20 ms (or `frameMs`) of quiet in its place. */
  gap(seq: number, push: PushFrame, frameMs = 20): void {
    this.#input(seq, new Float32Array(2 * Math.round((frameMs * RATE) / 1000)), push);
  }

  #input(seq: number, samples: Float32Array, push: PushFrame): void {
    const missing = this.#lastSeq === null ? 0 : seq - this.#lastSeq - 1;
    if (missing < 0 || missing > GAP_FRAMES) this.#stretch = new Stretch(this.speed);
    else for (let k = 0; k < missing; k++) this.#out(this.#stretch.push(new Float32Array(2 * FRAME)), push);
    this.#lastSeq = seq;
    this.#out(this.#stretch.push(samples), push);
  }

  #out(frames: Float32Array[], push: PushFrame): void {
    for (const f of frames) push(f, this.#outSeq++, this.#arrival);
  }
}
