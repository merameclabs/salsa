import assert from 'node:assert/strict';
import { test } from 'node:test';

import { HALF, OUT_RATE, Resampler } from './resample.ts';

/** `n` frames of a sine at `hz` and `rate`, planar stereo (the right channel inverted), from frame `from`. */
function sine(hz: number, rate: number, from: number, n: number): Float32Array {
  const out = new Float32Array(2 * n);
  for (let i = 0; i < n; i++) {
    const s = 0.25 * Math.sin((2 * Math.PI * hz * (from + i)) / rate);
    out[i] = s;
    out[n + i] = -s;
  }
  return out;
}

test('resampling to 48 kHz keeps a tone, its level and its length across blocks of any size', () => {
  for (const rate of [8_000, 22_050, 44_100, 48_000]) {
    const r = new Resampler(rate);
    const left: number[] = [];
    const right: number[] = [];
    // One second, in blocks of odd sizes (AAC's 1,024 among them): the state carries across them.
    let from = 0;
    for (let k = 0; from < rate; k++) {
      const n = Math.min([1, 7, 1024, 441, 2205][k % 5]!, rate - from);
      const out = r.process(sine(1000, rate, from, n));
      const m = out.length / 2;
      left.push(...out.subarray(0, m));
      right.push(...out.subarray(m));
      from += n;
    }
    // A second in is a second out, less the filter's half-width still inside it.
    const expected = OUT_RATE - Math.ceil((HALF * OUT_RATE) / rate);
    assert.ok(Math.abs(left.length - expected) <= 2, `${rate}: ${left.length} against ${expected}`);
    // Past the filter's start, and before its end: 1 kHz at a quarter of full scale.
    const steady = left.slice(4_800, left.length - 4_800);
    let ups = 0;
    for (let i = 1; i < steady.length; i++) if (steady[i - 1]! < 0 && steady[i]! >= 0) ups += 1;
    const hz = (ups * OUT_RATE) / steady.length;
    assert.ok(Math.abs(hz - 1000) < 5, `${rate}: ${hz} Hz`);
    const peak = steady.reduce((m, s) => Math.max(m, Math.abs(s)), 0);
    assert.ok(peak > 0.24 && peak < 0.26, `${rate}: peak ${peak}`);
    // No click at a block's edge: no step larger than the tone's own.
    const step = (2 * Math.PI * 1000 * 0.25) / OUT_RATE;
    for (let i = 4_801; i < left.length - 4_800; i++) {
      assert.ok(Math.abs(left[i]! - left[i - 1]!) < step * 1.1, `${rate}: a click at ${i}`);
    }
    // The right channel is the left's opposite.
    assert.ok(Math.abs(left[10_000]! + right[10_000]!) < 1e-6);
  }
});

test('a resampler refuses a rate above 48 kHz', () => {
  assert.throws(() => new Resampler(96_000), RangeError);
  assert.throws(() => new Resampler(0), RangeError);
});
