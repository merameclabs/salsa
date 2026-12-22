import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Inbox, Outbox, decodeMessage, encodeMessage } from './delivery.ts';
import type { FromWorker, Posted } from './protocol.ts';
import { Ring } from './ring.ts';

const diff = (seq: number, data: number[]): FromWorker => ({
  type: 'diff',
  diff: { seq, epoch: 1, cols: 80, rows: 24, data: new Uint8Array(data), full: false, echo_ack: seq },
});

test('messages round-trip through the codec, a diff and its bytes included', () => {
  const messages: FromWorker[] = [
    diff(4, [0x1b, 0x5b, 0x48, 0xff, 0]),
    { type: 'diff', diff: { seq: 5, epoch: 2, cols: 1, rows: 1, data: new Uint8Array(0), full: true, gap: [3, 2], colors: [1, 2, 3] } },
    { type: 'session', state: { status: 'open', target: 'dev-ssh', sessionId: 's-1', role: 'controller' } },
    { type: 'clipboard', text: 'é€\n"' },
    { type: 'rtt', srtt_ms: 12.5 },
    // A desktop's cursor, its pixels outside the JSON as a diff's bytes are.
    { type: 'cursor', cursor: { width: 1, height: 2, hot_x: 0, hot_y: 1, pixels: new Uint8Array([1, 2, 3, 255, 0, 0, 0, 0]) } },
  ];
  for (const m of messages) assert.deepEqual(decodeMessage(new Uint8Array(encodeMessage(m))), m);
});

/** A worker and page joined by a ring of `capacity`, or by posts alone; posts are held until delivered. */
function pair(capacity: number | undefined) {
  const buffer = capacity === undefined ? undefined : Ring.buffer(capacity);
  const posts: Posted[] = [];
  const applied: FromWorker[] = [];
  const outbox = new Outbox(buffer, (p) => posts.push(p));
  const inbox = new Inbox(buffer, (m) => applied.push(m));
  const deliver = () => {
    for (const p of posts.splice(0)) inbox.posted(p);
  };
  return { posts, applied, outbox, inbox, deliver };
}

test('the inbox applies ring and posted messages in order', () => {
  const { posts, applied, outbox, inbox, deliver } = pair(256);
  outbox.send(diff(1, [1]));
  outbox.send(diff(2, Array(300).fill(2))); // too big for the ring: posted
  outbox.send(diff(3, [3]));
  assert.deepEqual(posts.map((p) => ('seq' in p ? p.seq : 'wake')), ['wake', 2]);
  // A frame drains the ring before the post arrives: 1 applies, 3 waits for 2.
  inbox.drain();
  assert.deepEqual(applied.map((m) => (m.type === 'diff' ? m.diff.seq : 0)), [1]);
  deliver();
  assert.deepEqual(applied.map((m) => (m.type === 'diff' ? m.diff.seq : 0)), [1, 2, 3]);
  assert.deepEqual(applied[2], diff(3, [3]));
});

test('without a ring every message is posted', () => {
  const { posts, applied, outbox, deliver } = pair(undefined);
  outbox.send({ type: 'rtt', srtt_ms: 1 });
  outbox.send(diff(1, [1]));
  assert.deepEqual(posts.map((p) => ('seq' in p ? p.seq : 'wake')), [1, 2]);
  deliver();
  assert.deepEqual(applied, [{ type: 'rtt', srtt_ms: 1 }, diff(1, [1])]);
});

test('a wake is posted again once the page has drained the ring', () => {
  const { posts, applied, outbox, deliver } = pair(1024);
  outbox.send(diff(1, [1]));
  outbox.send(diff(2, [2]));
  assert.equal(posts.length, 1);
  deliver();
  assert.equal(applied.length, 2);
  outbox.send(diff(3, [3]));
  assert.equal(posts.length, 1);
  deliver();
  assert.equal(applied.length, 3);
});

test('a message that throws is reported, and the next ones still apply', () => {
  const errors: unknown[] = [];
  const applied: number[] = [];
  const inbox = new Inbox(
    undefined,
    (m) => {
      if (m.type === 'rtt' && m.srtt_ms === 1) throw new Error('boom');
      if (m.type === 'rtt') applied.push(m.srtt_ms);
    },
    (e) => errors.push(e),
  );
  inbox.posted({ seq: 1, message: { type: 'rtt', srtt_ms: 1 } });
  inbox.posted({ seq: 2, message: { type: 'rtt', srtt_ms: 2 } });
  assert.deepEqual(applied, [2]);
  assert.equal(errors.length, 1);
});
