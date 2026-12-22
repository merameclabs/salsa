import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { ToWorklet } from './protocol.ts';
import { REPLAY_FAST_FLOOR_MS, REPLAY_FLOOR_MS, ReplaySound } from './replay.ts';

/** A ReplaySound on a port that keeps what it is sent, with an `AudioDecoder` (never used here). */
function sound(): { s: ReplaySound; sent: ToWorklet[] } {
  (globalThis as { AudioDecoder?: unknown }).AudioDecoder ??= class {};
  const sent: ToWorklet[] = [];
  const s = new ReplaySound();
  s.port({ postMessage: (m: ToWorklet) => sent.push(m), close: () => {} } as unknown as MessagePort);
  return { s, sent };
}

test('playing at 1x to 8x begins the worklet at that speed, with the fast floor above 1x', () => {
  const { s, sent } = sound();
  s.begin(1);
  assert.deepEqual(sent, [{ type: 'begin', floorMs: REPLAY_FLOOR_MS, speed: 1 }]);
  assert.equal(s.view().state, 'playing');
  // Another speed while playing begins again; the same speed doesn't.
  s.speed = 4;
  s.begin(4);
  s.begin(4);
  assert.deepEqual(sent.slice(1), [{ type: 'end' }, { type: 'begin', floorMs: REPLAY_FAST_FLOOR_MS, speed: 4 }]);
  s.speed = 8;
  s.begin(8);
  assert.deepEqual(sent.at(-1), { type: 'begin', floorMs: REPLAY_FAST_FLOOR_MS, speed: 8 });
});

test('above 8x nothing begins, and the view says fast until a slower speed', () => {
  const { s, sent } = sound();
  s.speed = 16;
  s.begin(16);
  assert.deepEqual(sent, []);
  assert.equal(s.playing, false);
  assert.equal(s.view().state, 'fast');
  s.speed = 8;
  assert.equal(s.view().state, 'idle');
});
