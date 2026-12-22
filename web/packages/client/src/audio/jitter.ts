// The audio worklet's rules, as pure classes the worklet runs and the unit
// tests drive: the adaptive jitter buffer, and the meter that finds onsets and the frequency.
//
// - **The buffer** plays 128 samples a quantum from its head, or silence when it is empty: an
//   underrun, counted once each time it empties while playing. It buffers until its depth reaches
//   the target, then plays; after an underrun it buffers again. A buffer that holds frames and has
//   had none for the target, and at least 100 ms, plays what it holds: that is a sound's end, and
//   its last frame mustn't wait for the next sound.
// - **The target** is J + 20 ms, between a floor (40 ms over WebTransport, 80 over WSS) and 250 ms:
//   J is the largest arrival jitter over the last 2 s of sound (the frames of the last 100 seqs,
//   which run on across the host's pauses), each frame's |(arrival − the previous frame's
//   arrival) − 20 ms × the difference of their seqs|, leaving out a frame that came while the
//   buffer was empty (the first after a pause, which isn't loss) and one rebuilt from `red` (it
//   came with the frame after it). Counting sound rather than wall-clock time keeps what the link
//   taught across a pause, so the next sound starts at the target the last one needed.
// - **Trimming:** while playing, once the depth has stayed over the target + 40 ms for 500 ms, whole
//   frames are dropped from the head down to the target. That absorbs a slow audio clock and bursts.
//   Beyond [`MAX_DEPTH_MS`] (a context the browser holds suspended) the oldest frames go too.
// - **A gap** plays as 20 ms of silence in its place.
// - **AAC passthrough's frames** are 1,024 samples at the host's rate (23.2 ms at 44.1 kHz), resampled
//   to 48 kHz, and say how long they are (`frameMs`): the arrival jitter counts each seq as that long,
//   and a gap plays that long a silence.

/** The output rate. */
export const RATE = 48_000;
/** Samples a channel in one 20 ms frame. */
export const FRAME = 960;
/** Samples a channel in one render quantum. */
export const QUANTUM = 128;
/** The floors of the target, by transport. */
export const FLOOR_WEBTRANSPORT_MS = 40;
export const FLOOR_WSS_MS = 80;
/** The target's ceiling. */
export const MAX_TARGET_MS = 250;
/** The window J looks back over: 2 s of sound, in 20 ms frames. */
const JITTER_WINDOW_FRAMES = 100;
/** A buffer holding frames plays them once none has come for the target, and at least this long. */
export const TAIL_WAIT_MS = 100;
/** Trimming starts once the depth stays over the target by this much... */
const TRIM_OVER_MS = 40;
/** ...for this long. */
const TRIM_AFTER_MS = 500;
/** The most the buffer holds, whatever its state. */
export const MAX_DEPTH_MS = 2000;

const msOf = (samples: number): number => (samples * 1000) / RATE;
/** A gap's 20 ms: only ever read, so every gap shares it. */
const SILENCE = new Float32Array(FRAME);

/** One frame waiting: its two channels, and how far into them playing has come. */
interface Chunk {
  left: Float32Array;
  right: Float32Array;
  at: number;
}

export class JitterBuffer {
  #floorMs: number;
  #chunks: Chunk[] = [];
  /** Samples a channel waiting. */
  #depth = 0;
  #playing = false;
  /** Arrival jitter samples: each frame's seq, and its jitter. */
  #jitters: { seq: number; jitter: number }[] = [];
  #previous: { seq: number; arrival: number } | null = null;
  /** Samples played since the depth went over the target + 40 ms, or -1 while it isn't. */
  #overFor = -1;
  /** Samples pulled since the last frame or gap came. */
  #idle = 0;
  underruns = 0;
  trimmedMs = 0;
  /** Samples played from frames (silence not counted). */
  played = 0;

  constructor(floorMs: number = FLOOR_WEBTRANSPORT_MS) {
    this.#floorMs = floorMs;
  }

  /** A new attachment: everything starts again, with this floor. */
  reset(floorMs: number): void {
    this.#floorMs = floorMs;
    this.#chunks = [];
    this.#depth = 0;
    this.#playing = false;
    this.#jitters = [];
    this.#previous = null;
    this.#overFor = -1;
    this.#idle = 0;
  }

  get playing(): boolean {
    return this.#playing;
  }

  get depthMs(): number {
    return msOf(this.#depth);
  }

  /** J, the largest arrival jitter over the last 2 s of sound. */
  get jitterMs(): number {
    return this.#jitters.reduce((m, j) => Math.max(m, j.jitter), 0);
  }

  get targetMs(): number {
    return Math.min(MAX_TARGET_MS, Math.max(this.#floorMs, this.jitterMs + 20));
  }

  /** A decoded frame: planar stereo, 960 samples a channel (or AAC's `frameMs` at 48 kHz), left then right.
   * `arrival` is when the net worker received it, in ms; `recovered` when it was rebuilt from the next frame's
   * `red`. */
  push(samples: Float32Array, seq: number, arrival: number, recovered = false, frameMs = 20): void {
    const empty = this.#depth === 0;
    if (!recovered) {
      if (this.#previous !== null && !empty) {
        const jitter = Math.abs(arrival - this.#previous.arrival - frameMs * (seq - this.#previous.seq));
        this.#jitters.push({ seq, jitter });
      }
      this.#previous = { seq, arrival };
      while (this.#jitters.length > 0 && this.#jitters[0]!.seq <= seq - JITTER_WINDOW_FRAMES) this.#jitters.shift();
    }
    const n = samples.length / 2;
    this.#add({ left: samples.subarray(0, n), right: samples.subarray(n), at: 0 });
  }

  /** A lost frame: 20 ms (or `frameMs`) of silence in its place. */
  gap(frameMs = 20): void {
    const silence = frameMs === 20 ? SILENCE : new Float32Array(Math.round((frameMs * RATE) / 1000));
    this.#add({ left: silence, right: silence, at: 0 });
  }

  #add(chunk: Chunk): void {
    this.#chunks.push(chunk);
    this.#depth += chunk.left.length;
    this.#idle = 0;
    // A context held suspended plays nothing: the oldest go.
    while (msOf(this.#depth) > MAX_DEPTH_MS && this.#chunks.length > 1) this.#dropHead();
  }

  #dropHead(): void {
    const head = this.#chunks.shift();
    if (head === undefined) return;
    const left = head.left.length - head.at;
    this.#depth -= left;
    this.trimmedMs += msOf(left);
  }

  /** One quantum into `left` and `right`: from the head while playing, else silence. */
  pull(left: Float32Array, right: Float32Array): void {
    left.fill(0);
    right.fill(0);
    if (!this.#playing) {
      if (this.#depth === 0) return;
      const target = this.targetMs;
      // Below the target it waits for more, unless the sound has ended: its tail plays now.
      if (msOf(this.#depth) < target && msOf(this.#idle) < Math.max(target, TAIL_WAIT_MS)) {
        this.#idle += left.length;
        return;
      }
      this.#playing = true;
    }
    let filled = 0;
    while (filled < left.length && this.#chunks.length > 0) {
      const head = this.#chunks[0]!;
      const take = Math.min(left.length - filled, head.left.length - head.at);
      left.set(head.left.subarray(head.at, head.at + take), filled);
      right.set(head.right.subarray(head.at, head.at + take), filled);
      head.at += take;
      filled += take;
      this.#depth -= take;
      if (head.at === head.left.length) this.#chunks.shift();
    }
    this.played += filled;
    if (filled < left.length) {
      // It emptied while playing: an underrun, and it buffers again.
      this.underruns += 1;
      this.#playing = false;
      this.#overFor = -1;
      return;
    }
    this.#trim(filled);
  }

  /** Drops whole frames from the head down to the target, once the depth has stayed over the
   * target + 40 ms for 500 ms. */
  #trim(played: number): void {
    const target = this.targetMs;
    if (msOf(this.#depth) <= target + TRIM_OVER_MS) {
      this.#overFor = -1;
      return;
    }
    this.#overFor = this.#overFor < 0 ? 0 : this.#overFor + played;
    if (msOf(this.#overFor) < TRIM_AFTER_MS) return;
    // The head may be partly played: whole frames after it go first, then it if still over.
    while (this.#chunks.length > 1) {
      const next = this.#chunks[1]!;
      if (msOf(this.#depth - next.left.length) < target) break;
      this.#chunks.splice(1, 1);
      this.#depth -= next.left.length;
      this.trimmedMs += msOf(next.left.length);
    }
    this.#overFor = -1;
  }
}

/** Onsets and the frequency, on the worklet's output before the gain. */
export class Meter {
  /** Samples below 1/64 in a row, up to what counts as quiet. */
  #quiet = 0;
  /** Per quantum over the last 500 ms: upward zero crossings and the peak. */
  #crossings: number[] = [];
  #peaks: number[] = [];
  #samples: number[] = [];
  /** The sum of `#samples`. */
  #windowSamples = 0;
  #last = 0;

  static readonly LOUD = 1 / 64;
  static readonly QUIET_SAMPLES = (100 * RATE) / 1000;
  static readonly WINDOW_SAMPLES = (500 * RATE) / 1000;

  /** Measures one quantum of the left channel: the offset of an onset in it, or -1. An onset is a
   * sample of 1/64 or more after 100 ms or more of output below it. */
  measure(left: Float32Array): number {
    let onset = -1;
    let crossings = 0;
    let peak = 0;
    for (let i = 0; i < left.length; i++) {
      const s = left[i]!;
      const a = Math.abs(s);
      if (a >= Meter.LOUD) {
        if (onset < 0 && this.#quiet >= Meter.QUIET_SAMPLES) onset = i;
        this.#quiet = 0;
      } else if (this.#quiet < Meter.QUIET_SAMPLES) {
        this.#quiet += 1;
      }
      if (this.#last < 0 && s >= 0) crossings += 1;
      this.#last = s;
      if (a > peak) peak = a;
    }
    this.#crossings.push(crossings);
    this.#peaks.push(peak);
    this.#samples.push(left.length);
    this.#windowSamples += left.length;
    while (this.#windowSamples - this.#samples[0]! >= Meter.WINDOW_SAMPLES) {
      this.#windowSamples -= this.#samples.shift()!;
      this.#crossings.shift();
      this.#peaks.shift();
    }
    return onset;
  }

  /** The largest absolute sample over the last 500 ms. */
  get peak(): number {
    return this.#peaks.reduce((m, p) => Math.max(m, p), 0);
  }

  /** Upward zero crossings over the last 500 ms, a second; 0 while the peak is under 1/64. */
  get freqHz(): number {
    if (this.peak < Meter.LOUD) return 0;
    const samples = this.#windowSamples;
    const crossings = this.#crossings.reduce((n, x) => n + x, 0);
    return samples === 0 ? 0 : (crossings * RATE) / samples;
  }
}
