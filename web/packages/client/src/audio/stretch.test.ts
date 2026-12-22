import assert from 'node:assert/strict';
import { test } from 'node:test';

import { FRAME, RATE } from './jitter.ts';
import { GRAIN, Stretch, StretchFeed } from './stretch.ts';

/** `seconds` of a sine at `hz` and `amp` (silence before `fromSample`), as planar stereo frames. */
function sine(hz: number, seconds: number, amp = 0.5, fromSample = 0): Float32Array[] {
  const frames: Float32Array[] = [];
  const total = Math.round(seconds * RATE);
  for (let start = 0; start < total; start += FRAME) {
    const f = new Float32Array(2 * FRAME);
    for (let i = 0; i < FRAME; i++) {
      const n = start + i;
      const s = n < fromSample ? 0 : amp * Math.sin((2 * Math.PI * hz * (n - fromSample)) / RATE);
      f[i] = s;
      f[FRAME + i] = s;
    }
    frames.push(f);
  }
  return frames;
}

/** Everything `frames` stretch to at `speed`, the left channel only. */
function stretched(frames: Float32Array[], speed: number): Float32Array {
  const s = new Stretch(speed);
  const out: Float32Array[] = [];
  for (const f of frames) {
    for (const o of s.push(f)) {
      assert.equal(o.length, 2 * FRAME);
      out.push(o);
    }
  }
  const left = new Float32Array(out.length * FRAME);
  out.forEach((o, k) => left.set(o.subarray(0, FRAME), k * FRAME));
  return left;
}

/** Upward zero crossings a second. */
function freq(left: Float32Array): number {
  let ups = 0;
  for (let i = 1; i < left.length; i++) if (left[i - 1]! < 0 && left[i]! >= 0) ups += 1;
  return (ups * RATE) / left.length;
}

for (const speed of [2, 4, 8]) {
  test(`a tone at ${speed}x keeps its pitch and its level, and lasts 1/${speed} as long`, () => {
    // 441 Hz: its period divides neither the grain nor the hops, so grains placed blindly would beat.
    const input = sine(441, 8);
    const left = stretched(input, speed);
    const inSamples = input.length * FRAME;
    // All of it but the grain and the search still waiting for input.
    const expected = inSamples / speed;
    assert.ok(left.length <= expected, `${left.length} > ${expected}`);
    assert.ok(left.length >= expected - 2 * GRAIN, `${left.length} < ${expected - 2 * GRAIN}`);
    // After the first grain's fade in.
    const steady = left.subarray(GRAIN);
    const hz = freq(steady);
    assert.ok(Math.abs(hz - 441) < 441 * 0.02, `${hz} Hz`);
    // Each 10 ms keeps the tone's level: no grain meets the next out of phase.
    const rms = 0.5 / Math.SQRT2;
    for (let at = 0; at + 480 <= steady.length; at += 480) {
      let sum = 0;
      for (let i = at; i < at + 480; i++) sum += steady[i]! * steady[i]!;
      const r = Math.sqrt(sum / 480);
      assert.ok(r > rms * 0.85 && r < rms * 1.15, `at ${at}: ${r} against ${rms}`);
    }
  });

  test(`a sound starts at ${speed}x where its place in the input divided by ${speed} is`, () => {
    // Two seconds of quiet, then a tone.
    const onset = 2 * RATE + 123;
    const left = stretched(sine(300, 4, 0.5, onset), speed);
    const first = left.findIndex((s) => Math.abs(s) >= 1 / 64);
    assert.ok(first > 0);
    assert.ok(Math.abs(first - onset / speed) <= FRAME, `${first} against ${onset / speed}`);
  });
}

test('silence stretches to silence, and frames of any length give the same output', () => {
  const quiet = stretched(sine(441, 1, 0), 4);
  assert.ok(quiet.length > 0);
  assert.ok(quiet.every((s) => s === 0));
  // The same tone in pieces of 333 samples a channel.
  const whole = sine(523, 2);
  const flat = new Float32Array(whole.length * FRAME);
  whole.forEach((f, k) => flat.set(f.subarray(0, FRAME), k * FRAME));
  const pieces: Float32Array[] = [];
  for (let at = 0; at < flat.length; at += 333) {
    const part = flat.subarray(at, Math.min(flat.length, at + 333));
    const p = new Float32Array(2 * part.length);
    p.set(part);
    p.set(part, part.length);
    pieces.push(p);
  }
  assert.deepEqual(stretched(pieces, 2), stretched(whole, 2));
});

test("the feed numbers its frames from 0, each arriving with the input that completed it, and a missing frame is quiet in its place", () => {
  const input = sine(441, 2);
  const pushed: { seq: number; arrival: number; samples: Float32Array }[] = [];
  const push = (samples: Float32Array, seq: number, arrival: number) => pushed.push({ samples, seq, arrival });
  const feed = new StretchFeed(4);
  // Seqs from 100, 5 ms apart (the position passes them at 4x); the 11th frame never came, and
  // the 21st won't decode.
  input.forEach((f, k) => {
    if (k === 10) return;
    if (k === 20) feed.gap(100 + k, push);
    else feed.frame(100 + k, f, 1000 + 5 * k, push);
  });
  assert.deepEqual(
    pushed.map((p) => p.seq),
    pushed.map((_, k) => k),
  );
  // As many frames as from the whole input, holes and all: the sound stays in step.
  const whole: Float32Array[] = [];
  const reference = new StretchFeed(4);
  input.forEach((f, k) => reference.frame(k, k === 10 || k === 20 ? new Float32Array(2 * FRAME) : f, 0, (s) => whole.push(s)));
  assert.equal(pushed.length, whole.length);
  pushed.forEach((p, k) => assert.deepEqual(p.samples, whole[k]));
  // Each output frame of 20 ms takes 80 ms of input, which comes in 20 ms of the clock (a frame the
  // missing one completed, with the next one's arrival, 5 ms later).
  for (let k = 1; k < pushed.length; k++) {
    const step = pushed[k]!.arrival - pushed[k - 1]!.arrival;
    assert.ok(step >= 15 && step <= 25, `frame ${k}: ${step} ms after the one before`);
  }
});

test('the feed starts its stretch again after a jump of over a second, or back', () => {
  const tone = sine(441, 0.4);
  const count = (seqs: number[]): number => {
    let n = 0;
    const feed = new StretchFeed(2);
    seqs.forEach((seq, k) => feed.frame(seq, tone[k % tone.length]!, 0, () => (n += 1)));
    return n;
  };
  const run = Array.from({ length: 20 }, (_, k) => k);
  const quiet = new Stretch(2);
  let stillWaiting = 0;
  for (let k = 0; k < 20; k++) stillWaiting += quiet.push(new Float32Array(2 * FRAME)).length;
  // A second run after a jump of 51 frames, or back: what the first held back is dropped, and none of
  // the 51 is made up.
  assert.equal(count([...run, ...run.map((k) => k + 71)]), 2 * stillWaiting);
  assert.equal(count([...run, ...run]), 2 * stillWaiting);
  // A jump of 50 is quiet in the stretch: 50 frames more input, 25 more out at 2x.
  assert.equal(count([...run, ...run.map((k) => k + 70)]), count(Array.from({ length: 90 }, (_, k) => k)));
});
