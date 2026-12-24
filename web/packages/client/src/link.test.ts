import assert from 'node:assert/strict';
import { afterEach, beforeEach, test } from 'node:test';

import { Link } from './link.ts';
import type { ToWorker } from './net/protocol.ts';
import type { TicketRequest, TicketSource } from './net/tickets.ts';

/** The messages a fake net worker was posted, by type, and in full. */
let posted: string[] = [];
let messages: ToWorker[] = [];

class FakeWorker {
  postMessage(message: ToWorker): void {
    posted.push(message.type);
    messages.push(message);
  }
  addEventListener(): void {}
  terminate(): void {}
}

const saved = { Worker: globalThis.Worker, raf: globalThis.requestAnimationFrame, caf: globalThis.cancelAnimationFrame };
beforeEach(() => {
  posted = [];
  messages = [];
  Object.assign(globalThis, { Worker: FakeWorker, requestAnimationFrame: () => 0, cancelAnimationFrame: () => {} });
});
afterEach(() => {
  Object.assign(globalThis, { Worker: saved.Worker, requestAnimationFrame: saved.raf, cancelAnimationFrame: saved.caf });
});

const keys = {} as CryptoKeyPair;
const tickets = (async () => { throw new Error('no tickets here'); }) as TicketSource;

test("a join posted before the worker's init reaches it after the init, in order (app-browser-matrix: Firefox's take-over)", () => {
  const link = new Link('net-worker.js', tickets);
  // What the worker takes without a connection goes at once.
  link.post({ type: 'displayPort', port: {} as MessagePort });
  link.post({ type: 'visibility', state: 'visible' });
  // A join's promises may settle before the session's key pair: the worker would drop these.
  link.post({ type: 'audioAsk', asked: true });
  link.post({ type: 'join', sessionId: 's-1', egress: 'v' });
  assert.deepEqual(posted, ['displayPort', 'visibility']);
  link.init(keys, 'auto');
  assert.deepEqual(posted, ['displayPort', 'visibility', 'init', 'audioAsk', 'join']);
  // After the init, everything goes at once.
  link.post({ type: 'close' });
  assert.deepEqual(posted.at(-1), 'close');
  link.dispose();
});

test('a link ended before its init posts nothing it held', () => {
  const link = new Link('net-worker.js', tickets);
  link.post({ type: 'join', sessionId: 's-1', egress: 'v' });
  link.dispose();
  link.init(keys, 'auto');
  assert.deepEqual(posted, []);
});

test("the ticket source's dialAhead goes to the worker with its init", () => {
  const link = new Link('net-worker.js', Object.assign((r: TicketRequest, s: AbortSignal) => tickets(r, s), { dialAhead: 'wss://salsa.example/swp' }));
  link.init(keys, 'auto');
  assert.deepEqual(messages.at(-1), { type: 'init', keys, transport: 'auto', dialAhead: 'wss://salsa.example/swp' });
  link.dispose();
});

test('frames run only when asked for: one for a wake, however often, and the next for a wake from a frame', () => {
  // The browser's frames, by hand: each `frame()` runs the callbacks asked for.
  let asked: (() => void)[] = [];
  Object.assign(globalThis, {
    requestAnimationFrame: (f: () => void) => asked.push(f),
    cancelAnimationFrame: () => (asked = []),
  });
  const frame = (): boolean => {
    const run = asked;
    asked = [];
    for (const f of run) f();
    return run.length > 0;
  };
  const link = new Link('net-worker.js', tickets);
  let frames = 0;
  let again = 0;
  link.onFrame(() => {
    frames += 1;
    if (again-- > 0) link.wake();
  });
  // Nothing asked: no frame, however long the page lives.
  assert.equal(frame(), false);
  assert.equal(frames, 0);
  // One wake, however often, is one frame.
  link.wake();
  link.wake();
  assert.equal(asked.length, 1);
  assert.equal(frame(), true);
  assert.equal(frame(), false);
  assert.equal(frames, 1);
  // Work that wakes the link from its frame has the next one too.
  again = 2;
  link.wake();
  while (frame());
  assert.equal(frames, 1 + 3);
  // An ended worker's frames go on (its terminal still shows); a disposed link's don't.
  link.terminate();
  link.wake();
  assert.equal(frame(), true);
  assert.equal(frames, 5);
  link.wake();
  link.dispose();
  link.wake();
  assert.equal(frame(), false);
  assert.equal(frames, 5);
});
