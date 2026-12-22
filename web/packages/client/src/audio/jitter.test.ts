import assert from 'node:assert/strict';
import { test } from 'node:test';

import { FRAME, JitterBuffer, MAX_TARGET_MS, Meter, QUANTUM, RATE, TAIL_WAIT_MS } from './jitter.ts';

/** A frame of planar stereo, each sample `value`. */
function frame(value = 0.5): Float32Array {
  return new Float32Array(2 * FRAME).fill(value);
}

/** Pulls `n` quanta: how many of them were silent. */
function pull(b: JitterBuffer, n: number): number {
  const left = new Float32Array(QUANTUM);
  const right = new Float32Array(QUANTUM);
  let silent = 0;
  for (let i = 0; i < n; i++) {
    b.pull(left, right);
    if (left.every((s) => s === 0)) silent += 1;
  }
  return silent;
}

test('it buffers to the target before it plays, and again after an underrun', () => {
  const b = new JitterBuffer(40);
  assert.equal(b.targetMs, 40);
  b.push(frame(), 1, 0);
  // 20 ms of 40: silence, and no underrun.
  assert.equal(pull(b, 1), 1);
  assert.equal(b.playing, false);
  assert.equal(b.underruns, 0);
  b.push(frame(), 2, 20);
  assert.equal(b.depthMs, 40);
  // At the target it plays: 40 ms are 15 quanta.
  assert.equal(pull(b, 15), 0);
  assert.equal(b.playing, true);
  // The rest of the 40 ms, then silence: one underrun, however long it lasts.
  pull(b, 30);
  assert.equal(b.underruns, 1);
  assert.equal(b.playing, false);
  // It buffers again: one frame isn't enough.
  b.push(frame(), 3, 1000);
  assert.equal(pull(b, 1), 1);
  b.push(frame(), 4, 1020);
  assert.equal(pull(b, 1), 0);
  assert.equal(b.underruns, 1);
  assert.equal(b.played > 0, true);
});

test('the target follows the arrival jitter between its floor and 250 ms', () => {
  const b = new JitterBuffer(40);
  // On time: J is 0, so the floor.
  for (let s = 1; s <= 5; s++) b.push(frame(), s, s * 20);
  assert.equal(b.jitterMs, 0);
  assert.equal(b.targetMs, 40);
  // Frame 6 comes 50 ms late, then 7 on its time: J is 50, the target 70.
  b.push(frame(), 6, 6 * 20 + 50);
  b.push(frame(), 7, 7 * 20);
  assert.equal(b.jitterMs, 50);
  assert.equal(b.targetMs, 70);
  // A frame rebuilt from red comes with the one after it: it doesn't count.
  b.push(frame(), 8, 9 * 20, true);
  b.push(frame(), 9, 9 * 20);
  assert.equal(b.jitterMs, 50);
  // 2 s later the late frame is out of the window.
  for (let s = 10; s <= 120; s++) b.push(frame(), s, s * 20);
  assert.equal(b.jitterMs, 0);
  // Huge jitter: the ceiling. WSS: the deeper floor.
  b.push(frame(), 121, 121 * 20 + 900);
  assert.equal(b.targetMs, MAX_TARGET_MS);
  const wss = new JitterBuffer(80);
  wss.push(frame(), 1, 0);
  wss.push(frame(), 2, 20);
  assert.equal(wss.targetMs, 80);
  // A frame that came while the buffer was empty (after a pause) isn't jitter.
  const paused = new JitterBuffer(40);
  paused.push(frame(), 1, 0);
  paused.push(frame(), 2, 20);
  pull(paused, 200);
  assert.equal(paused.depthMs, 0);
  paused.push(frame(), 3, 5000);
  assert.equal(paused.jitterMs, 0);
});

test("a sound's last frame plays when no more come, and doesn't wait for the next sound", () => {
  // The adapter flushes a sound's partial last frame 100 ms after its last wave, after the
  // page's buffer has run dry. That frame is below the target, and used to wait there for the next
  // sound, which then counted the whole pause as jitter.
  const b = new JitterBuffer(40);
  for (let s = 1; s <= 3; s++) b.push(frame(), s, s * 20);
  pull(b, 60);
  assert.equal(b.underruns, 1);
  assert.equal(b.depthMs, 0);
  b.push(frame(), 4, 160);
  // It waits for more while the sound may go on...
  const wait = Math.ceil((TAIL_WAIT_MS * RATE) / 1000 / QUANTUM);
  assert.equal(pull(b, wait - 1), wait - 1);
  assert.equal(b.depthMs, 20);
  // ...then plays its tail, and is empty for the next sound.
  // The last quantum of the wait is silent; then 20 ms play (7.5 quanta), and it runs dry.
  assert.equal(pull(b, 1 + 8), 1);
  assert.equal(b.depthMs, 0);
  assert.equal(b.underruns, 2);
  // The next sound, 5 s on: its first frame came to an empty buffer, so the pause isn't jitter.
  b.push(frame(), 5, 5160);
  b.push(frame(), 6, 5180);
  assert.equal(b.jitterMs, 0);
  assert.equal(b.targetMs, 40);
  // A buffer that reaches its target while waiting plays at once, as before.
  const full = new JitterBuffer(40);
  full.push(frame(), 1, 0);
  assert.equal(pull(full, 3), 3);
  full.push(frame(), 2, 20);
  assert.equal(pull(full, 1), 0);
});

test('a pause keeps the jitter the last sound learned, and 2 s of sound ages it out', () => {
  const b = new JitterBuffer(40);
  // A sound whose frame 5 came 30 ms late: J is 30, the target 50.
  for (let s = 1; s <= 10; s++) b.push(frame(), s, s * 20 + (s === 5 ? 30 : 0));
  assert.equal(b.jitterMs, 30);
  pull(b, 400);
  assert.equal(b.depthMs, 0);
  // 10 s of silence (the host sends nothing, and seq runs on): the next sound starts at 50 ms.
  b.push(frame(), 11, 10_000);
  assert.equal(b.targetMs, 50);
  // 2 s of sound on time later, the old jitter is out of the window.
  for (let s = 12; s <= 105; s++) b.push(frame(), s, 10_000 + (s - 11) * 20);
  assert.equal(b.jitterMs, 30, 'frames 5 and 6 are still within the last 100 seqs');
  b.push(frame(), 106, 10_000 + 95 * 20);
  assert.equal(b.jitterMs, 0);
});

test('a backlog over the target is trimmed in whole frames', () => {
  const b = new JitterBuffer(40);
  // 600 ms on time (J is 0): the target is the floor, 40 ms.
  for (let s = 1; s <= 30; s++) b.push(frame(), s, s * 20);
  assert.equal(b.targetMs, 40);
  // Playing, over the target + 40 ms: nothing goes before 500 ms of it.
  pull(b, 180);
  assert.equal(b.trimmedMs, 0);
  // At 500 ms whole frames go from behind the head, down to the target.
  pull(b, 20);
  assert.equal(b.trimmedMs, 40);
  assert.ok(b.depthMs >= 20 && b.depthMs < 40, `depth ${b.depthMs}`);
  assert.equal(b.underruns, 0);
  // A buffer the browser never plays keeps 2 s at most.
  const held = new JitterBuffer(40);
  for (let s = 1; s <= 200; s++) held.push(frame(), s, s * 20);
  assert.equal(held.depthMs, 2000);
  assert.equal(held.trimmedMs, 2000);
});

test('a gap plays as 20 ms of silence in its place', () => {
  const b = new JitterBuffer(40);
  b.push(frame(0.5), 1, 0);
  b.gap();
  b.push(frame(0.25), 3, 40);
  assert.equal(b.depthMs, 60);
  const left = new Float32Array(QUANTUM);
  const right = new Float32Array(QUANTUM);
  const out: number[] = [];
  for (let i = 0; i < 22; i++) {
    b.pull(left, right);
    out.push(...left);
  }
  // 960 of the first frame, 960 of silence, then the third.
  assert.ok(out.slice(0, 960).every((s) => s === 0.5));
  assert.ok(out.slice(960, 1920).every((s) => s === 0));
  assert.ok(out.slice(1920, 2816).every((s) => s === 0.25));
});

test('an onset is the first loud sample after 100 ms of quiet, and the frequency counts upward zero crossings', () => {
  const m = new Meter();
  const quantum = (f: (i: number) => number, from: number) => {
    const q = new Float32Array(QUANTUM);
    for (let i = 0; i < QUANTUM; i++) q[i] = f(from + i);
    return q;
  };
  // 100 ms of silence (38 quanta are 4,864 samples), then a 1 kHz tone at a quarter of full scale.
  for (let k = 0; k < 38; k++) assert.equal(m.measure(new Float32Array(QUANTUM)), -1);
  assert.equal(m.freqHz, 0);
  const tone = (n: number) => 0.25 * Math.sin((2 * Math.PI * 1000 * n) / RATE);
  // The tone starts 10 samples into the quantum, after sin(0) = 0.
  const first = m.measure(quantum((n) => (n < 10 ? 0 : tone(n - 10)), 0));
  assert.equal(first, 11, 'the first sample of 1/64 or more');
  let n = QUANTUM;
  for (let k = 0; k < 400; k++, n += QUANTUM) assert.equal(m.measure(quantum((x) => tone(x - 10), n)), -1);
  assert.ok(Math.abs(m.freqHz - 1000) < 5, `${m.freqHz} Hz`);
  assert.ok(Math.abs(m.peak - 0.25) < 0.001, `peak ${m.peak}`);
  // A pause under 100 ms isn't quiet enough for a new onset; one of 100 ms is.
  for (let k = 0; k < 20; k++) m.measure(new Float32Array(QUANTUM));
  assert.equal(m.measure(quantum(() => 0.5, 0)), -1);
  for (let k = 0; k < 38; k++) m.measure(new Float32Array(QUANTUM));
  assert.equal(m.measure(quantum(() => 0.5, 0)), 0);
  // Quiet output: no frequency.
  for (let k = 0; k < 200; k++) m.measure(quantum(() => 0.001 * Math.sin(k), 0));
  assert.equal(m.freqHz, 0);
});

test("AAC passthrough's frames count their own length: on time, no jitter; a gap plays that long", () => {
  const ms = (1024 * 1000) / 44_100;
  const n = Math.round((ms * RATE) / 1000);
  const b = new JitterBuffer(40);
  // AAC frames resampled to 48 kHz, each arriving exactly its length after the one before.
  for (let seq = 1; seq <= 10; seq++) b.push(new Float32Array(2 * n).fill(0.5), seq, seq * ms, false, ms);
  assert.ok(b.jitterMs < 0.001, `jitter ${b.jitterMs}`);
  assert.equal(b.targetMs, 40);
  // Counted as 20 ms frames, the same arrivals would look 3.2 ms late each.
  const twenty = new JitterBuffer(40);
  for (let seq = 1; seq <= 10; seq++) twenty.push(new Float32Array(2 * n).fill(0.5), seq, seq * ms);
  assert.ok(twenty.jitterMs > 3, `jitter ${twenty.jitterMs}`);
  // A lost AAC frame is its own length of silence.
  const depth = b.depthMs;
  b.gap(ms);
  assert.ok(Math.abs(b.depthMs - depth - ms) < 0.05, `${b.depthMs - depth} ms`);
});
