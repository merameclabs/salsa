import assert from 'node:assert/strict';
import { afterEach, beforeEach, test } from 'node:test';

import { Link } from './link.ts';
import { publicJwk } from './net/pop.ts';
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

/** A link whose fake worker's messages can be delivered: `fromWorker(message)`. */
function heardLink(source: TicketSource): { link: Link; fromWorker: (message: unknown) => void } {
  let heard: (e: { data: unknown }) => void = () => {};
  let seq = 0;
  class HeardWorker extends FakeWorker {
    override addEventListener(type?: string, listener?: (e: { data: unknown }) => void): void {
      if (type === 'message' && listener !== undefined) heard = listener;
    }
  }
  Object.assign(globalThis, { Worker: HeardWorker });
  const link = new Link('net-worker.js', source);
  return { link, fromWorker: (message) => heard({ data: { seq: ++seq, message } }) };
}

const turn = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));
const popKeys = (): Promise<CryptoKeyPair> => crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
const TICKET = { ticket: 't', url: 'wss://salsa.example/swp', edge: 'e', webtransport: null };

test("an open's ticket is asked of the host as the open begins, and the worker's request for it takes that answer", async () => {
  const asked: TicketRequest[] = [];
  const { link, fromWorker } = heardLink(async (request) => {
    asked.push(request);
    return TICKET;
  });
  const pair = await popKeys();
  link.init(pair, 'auto');
  link.launchAhead('db-1', pair);
  // The worker is told at once; the host is asked before any request of the worker's comes.
  assert.equal(posted.at(-1), 'launchAhead');
  await turn();
  assert.equal(asked.length, 1);
  const request = asked[0]!;
  assert.equal(request.kind === 'open' && request.target, 'db-1');
  // The worker's request for the same open, with the same key: the host isn't asked again.
  fromWorker({ type: 'ticketRequest', id: 7, request });
  await turn();
  assert.equal(asked.length, 1);
  assert.deepEqual(messages.at(-1), { type: 'ticket', id: 7, ticket: TICKET, error: null });
  // The next request has no answer waiting: the host is asked.
  fromWorker({ type: 'ticketRequest', id: 8, request });
  await turn();
  assert.equal(asked.length, 2);
  link.dispose();
});

test('with the key\'s public half at hand, an open\'s ticket is asked for before launchAhead returns', async () => {
  const asked: TicketRequest[] = [];
  const { link, fromWorker } = heardLink(async (request) => {
    asked.push(request);
    return TICKET;
  });
  const pair = await popKeys();
  const jwk = await publicJwk(pair.publicKey);
  link.init(pair, 'auto');
  link.launchAhead('db-1', pair, jwk);
  // No turn of the thread between: the request is out while the caller's work goes on.
  assert.equal(asked.length, 1);
  assert.deepEqual(asked[0], { kind: 'open', target: 'db-1', jwk });
  // And the worker's request for that open, with that key, takes its answer.
  fromWorker({ type: 'ticketRequest', id: 3, request: asked[0]! });
  await turn();
  assert.equal(asked.length, 1);
  assert.deepEqual(messages.at(-1), { type: 'ticket', id: 3, ticket: TICKET, error: null });
  link.dispose();
});

test('a ticket asked ahead is given up by any other request, by its own failure once taken, and by the link ending', async () => {
  const asked: { request: TicketRequest; signal: AbortSignal }[] = [];
  let fail = false;
  const { link, fromWorker } = heardLink(async (request, signal) => {
    asked.push({ request, signal });
    if (fail) throw new Error('refused');
    return TICKET;
  });
  const pair = await popKeys();
  link.init(pair, 'auto');
  // Another attachment's request comes first: the answer asked ahead is aborted, not handed over.
  link.launchAhead('db-1', pair);
  await turn();
  fromWorker({ type: 'ticketRequest', id: 1, request: { kind: 'join', session: 's-1', jwk: asked[0]!.request.jwk } });
  await turn();
  assert.equal(asked[0]!.signal.aborted, true);
  assert.equal(asked.length, 2);
  // Another target's open doesn't take it either, nor one with another key.
  link.launchAhead('db-1', pair);
  await turn();
  fromWorker({ type: 'ticketRequest', id: 2, request: { kind: 'open', target: 'db-2', jwk: asked[0]!.request.jwk } });
  await turn();
  assert.equal(asked[2]!.signal.aborted, true);
  assert.equal(asked.length, 4);
  // A failure is the request's to hear.
  fail = true;
  link.launchAhead('db-1', pair);
  await turn();
  fromWorker({ type: 'ticketRequest', id: 3, request: asked[4]!.request });
  await turn();
  assert.deepEqual(messages.at(-1), { type: 'ticket', id: 3, ticket: null, error: { code: null, message: 'refused' } });
  // The worker withdraws a request that took the answer: it is aborted.
  fail = false;
  link.launchAhead('db-1', pair);
  await turn();
  const before = messages.length;
  const slow = asked.at(-1)!;
  fromWorker({ type: 'ticketRequest', id: 4, request: slow.request });
  fromWorker({ type: 'ticketAbort', id: 4 });
  await turn();
  assert.equal(slow.signal.aborted, true);
  assert.equal(messages.length, before);
  // And the link's end aborts one nobody took.
  link.launchAhead('db-1', pair);
  await turn();
  link.dispose();
  assert.equal(asked.at(-1)!.signal.aborted, true);
});
