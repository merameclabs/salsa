import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { RunEvent } from '@salsa/api';

import { offsetOf, recordingOf } from './moments.ts';

const event = (seq: number, kind: string, detail: Record<string, unknown> = {}): RunEvent => ({ seq, at: '2026-12-28T05:00:00.000Z', kind, text: '', detail }) as RunEvent;
const session = (target: string, n: number) => ({ target, kind: 'desktop' as const, handle: `sh-${n}`, recording: `s-${n}` });

test("a step's moment is in the recording of the session open then, its own target's in a run over several", () => {
  const run = { sessions: [session('a', 1), session('b', 2), session('a', 3)] };
  const events = [
    event(0, 'started'),
    event(1, 'session', { handle: 'sh-1', target: 'a' }),
    event(2, 'session', { handle: 'sh-2', target: 'b' }),
    event(3, 'action', { tool: 'act', target: 'a' }),
    event(4, 'action', { tool: 'act', target: 'b' }),
    // It slept, and opened its session on a again.
    event(5, 'session', { handle: 'sh-3', target: 'a' }),
    event(6, 'action', { tool: 'act', target: 'a' }),
    event(7, 'model'),
  ];
  assert.deepEqual(events.map((e) => recordingOf(run, events, e)), ['s-1', 's-1', 's-2', 's-1', 's-2', 's-3', 's-3', 's-3']);
  assert.equal(recordingOf({ sessions: [] }, events, events[3]!), null);
  assert.equal(recordingOf({ sessions: [{ ...session('a', 1), recording: '' }] }, events, events[3]!), null);
});

test('a moment is shown a second early, and never before the start', () => {
  const started = '2026-12-28T05:00:00Z';
  assert.equal(offsetOf(Date.parse(started) + 61_250, started), 60_250);
  assert.equal(offsetOf(Date.parse(started) + 300, started), 0);
});
