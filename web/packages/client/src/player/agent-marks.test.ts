import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Marked } from './agent-marks.ts';
import { Kind, type RecordEntry } from '../records.ts';
import { MAX_MARKS } from '../swp/index.ts';

const event = (v: unknown, t_us = 0, kind: number = Kind.event): RecordEntry => ({
  t_us,
  kind,
  payload: new TextEncoder().encode(JSON.stringify(v)),
});
const mark = (id: number, t_us = 0, screen = { width: 1920, height: 1080 }) =>
  event(
    { event: 'mark', call: 2, by: 'dev', id, type: id % 2 === 0 ? 'note' : 'circle', rect: { x: 10 * id, y: 20, width: id % 2 === 0 ? 0 : 30, height: id % 2 === 0 ? 0 : 40 }, label: id % 2 === 0 ? '' : 'Sign in', text: id % 2 === 0 ? 'Click <b>here</b>' : '', screen },
    t_us,
  );
const ended = (ids: number[], t_us = 0) => event({ event: 'mark_ended', ids, why: 'cleared' }, t_us);

test('a mark is shown from its mark event until its mark_ended, as the watching tab’s Marks', () => {
  const m = new Marked();
  // Read anew each time: an assertion narrows a property it reads.
  const shown = () => m.marks;
  assert.equal(shown(), null);
  assert.equal(m.take(event({ event: 'lease', op: 'take' })), false);
  assert.equal(m.take(mark(1)), true);
  assert.equal(m.take(mark(2)), true);
  // The same id again, another kind's bytes, a broken payload or mark: nothing changes.
  assert.equal(m.take(mark(1)), false);
  assert.equal(m.take(event({ event: 'mark', id: 5 }, 0, Kind.reply)), false);
  assert.equal(m.take({ t_us: 0, kind: Kind.event, payload: new Uint8Array([0x7b]) }), false);
  for (const bad of [{ type: 'arrow' }, { rect: { x: -1, y: 0, width: 0, height: 0 } }, { screen: { width: 0, height: 9 } }, { text: 3 }]) {
    const v = JSON.parse(new TextDecoder().decode(mark(7).payload)) as Record<string, unknown>;
    assert.equal(m.take(event({ ...v, ...bad })), false, JSON.stringify(bad));
  }
  assert.deepEqual(shown(), {
    type: 'Marks',
    screen: [1920, 1080],
    ids: [1, 2],
    kinds: ['circle', 'note'],
    rects: [10, 20, 30, 40, 20, 20, 0, 0],
    labels: ['Sign in', ''],
    texts: ['', 'Click <b>here</b>'],
  });
  assert.equal(m.take(ended([1, 9])), true);
  assert.deepEqual(shown()?.ids, [2]);
  assert.equal(m.take(ended([1])), false);
  // The session's end ends the rest.
  assert.equal(m.take(event({ event: 'end', reason: 'closed' })), true);
  assert.equal(shown(), null);
  assert.equal(m.take(event({ event: 'end', reason: 'closed' })), false);
});

test('at most MAX_MARKS are shown, the oldest giving way', () => {
  const m = new Marked();
  for (let id = 1; id <= MAX_MARKS + 1; id++) m.take(mark(id));
  assert.equal(m.marks?.ids.length, MAX_MARKS);
  assert.equal(m.marks?.ids[0], 2);
});

test('a seek takes the marks up to its target ahead of playback, which then takes the rest', () => {
  const m = new Marked();
  const queue = [mark(1, 100), mark(2, 200), ended([1, 2], 300), mark(3, 400)];
  // A seek back into the first two, after the stream's start: they show.
  assert.equal(m.ahead(queue, 250), true);
  assert.deepEqual(m.marks?.ids, [1, 2]);
  // Playback passes them, and goes on: the clear, then the third.
  assert.equal(m.pass(queue.slice(0, 2)), false);
  assert.equal(m.pass(queue.slice(2)), true);
  assert.deepEqual(m.marks?.ids, [3]);
  m.clear();
  assert.equal(m.marks, null);
});
