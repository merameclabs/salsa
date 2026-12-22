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
