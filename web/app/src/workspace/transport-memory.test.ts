// The app's memory of WebTransport to each edge (transport-memory.ts).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Ticket, TicketRequest } from '@salsa/client';

import { MEMORY_KEY, type MemoryStorage, REMEMBER_MS, rememberingTickets } from './transport-memory.ts';

const HASH = 'ab'.repeat(32);
const REQUEST: TicketRequest = { kind: 'open', target: 'dev-ssh', jwk: { kty: 'EC', crv: 'P-256', x: 'x', y: 'y' } };

function ticket(url = 'wss://salsa.example:8443/swp', offered = true): Ticket {
  return { ticket: 't', url, edge: 'e', webtransport: offered ? { certificate_hashes: [HASH] } : null };
}

class Store implements MemoryStorage {
  readonly items = new Map<string, string>();
  getItem(key: string): string | null {
    return this.items.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    this.items.set(key, value);
  }
}

/** A session's source over `store`, at the time `clock.now`, whose host answers `next()`. */
function session(store: MemoryStorage | null, clock: { now: number }, next: () => Ticket = () => ticket()) {
  return rememberingTickets(async () => next(), store, () => clock.now);
}

const signal = new AbortController().signal;

/** Where a session's ticket source says it dials ahead (the library reads the property). */
function aheadOf(s: { tickets: unknown }): unknown {
  return (s.tickets as { dialAhead?: unknown }).dialAhead;
}

/** The page's location, as the memory reads it: Salsa's own, where its tickets go. */
function page(origin = 'https://salsa.example:8443'): void {
  const url = new URL(origin);
  Object.assign(globalThis, { location: { host: url.host, origin: url.origin } });
}
page();

test('a race WebTransport lost is remembered for the hour: the next sessions get no WebTransport, then it is offered again', async () => {
  const store = new Store();
  const clock = { now: 1_000_000 };
  const first = session(store, clock);
  assert.deepEqual((await first.tickets(REQUEST, signal)).webtransport, { certificate_hashes: [HASH] });
  // Until the session is open on that connection, nothing is learnt: a status before it may name
  // the connection before.
  first.status('connecting', 'wss');
  assert.equal(store.items.size, 0);
  first.status('open', 'wss');
  assert.deepEqual(JSON.parse(store.items.get(MEMORY_KEY)!), { 'salsa.example:8443': 1_000_000 });

  clock.now += REMEMBER_MS - 1;
  const second = session(store, clock);
  const plain = await second.tickets(REQUEST, signal);
  assert.equal(plain.webtransport, null);
  assert.equal(plain.ticket, 't');
  // A session offered none learns nothing from its WSS.
  second.status('open', 'wss');
  assert.deepEqual(JSON.parse(store.items.get(MEMORY_KEY)!), { 'salsa.example:8443': 1_000_000 });

  clock.now += 1;
  const third = session(store, clock);
  assert.deepEqual((await third.tickets(REQUEST, signal)).webtransport, { certificate_hashes: [HASH] });
});

test('a race WebTransport wins forgets the loss; each edge is its own', async () => {
  const store = new Store();
  const clock = { now: 5_000 };
  const a = session(store, clock, () => ticket('wss://a.example/swp'));
  await a.tickets(REQUEST, signal);
  a.status('open', 'wss');
  const b = session(store, clock, () => ticket('wss://b.example:9443/swp'));
  assert.notEqual((await b.tickets(REQUEST, signal)).webtransport, null, 'another edge is raced');
  b.status('open', 'webtransport');
  assert.deepEqual(JSON.parse(store.items.get(MEMORY_KEY)!), { 'a.example': 5_000 });
  // Its WebTransport wins after all (`?transport=` aside, a page raced it before the loss).
  store.items.set(MEMORY_KEY, JSON.stringify({ 'a.example': 5_000 - REMEMBER_MS }));
  const again = session(store, clock, () => ticket('wss://a.example/swp'));
  assert.notEqual((await again.tickets(REQUEST, signal)).webtransport, null);
  again.status('open', 'webtransport');
  assert.deepEqual(JSON.parse(store.items.get(MEMORY_KEY)!), {});
});

test('each ticket is learnt from once, by the connection it made; a reconnect races again', async () => {
  const store = new Store();
  const clock = { now: 7_000 };
  const s = session(store, clock);
  await s.tickets(REQUEST, signal);
  s.status('open', 'webtransport');
  // The session's later statuses teach nothing more.
  s.status('open', 'wss');
  assert.equal(store.items.get(MEMORY_KEY) ?? '{}', '{}');
  // A resume's ticket raced again, and WSS won it.
  await s.tickets({ kind: 'resume', session: 's', viewer: 'v', jwk: REQUEST.jwk }, signal);
  s.status('reconnecting', 'webtransport');
  s.status('open', 'wss');
  assert.deepEqual(JSON.parse(store.items.get(MEMORY_KEY)!), { 'salsa.example:8443': 7_000 });
});

test('no storage, or a value that is not ours, remembers nothing and offers what the host gave', async () => {
  const clock = { now: 1 };
  const none = session(null, clock);
  assert.notEqual((await none.tickets(REQUEST, signal)).webtransport, null);
  none.status('open', 'wss');
  assert.notEqual((await none.tickets(REQUEST, signal)).webtransport, null);

  for (const value of ['not json', '[1]', '{"salsa.example:8443": "x"}', '{"salsa.example:8443": 99}']) {
    const store = new Store();
    store.items.set(MEMORY_KEY, value);
    const s = session(store, clock);
    // 99 is later than now: a clock set back, not a loss within the hour.
    assert.notEqual((await s.tickets(REQUEST, signal)).webtransport, null, value);
  }
  const refusing: MemoryStorage = {
    getItem: () => {
      throw new Error('SecurityError');
    },
    setItem: () => {
      throw new Error('QuotaExceededError');
    },
  };
  const s = session(refusing, clock);
  assert.notEqual((await s.tickets(REQUEST, signal)).webtransport, null);
  s.status('open', 'wss');
});

test('a ticket that offers no WebTransport is passed on as it is, and teaches nothing', async () => {
  const store = new Store();
  const s = session(store, { now: 1 }, () => ticket(undefined, false));
  assert.equal((await s.tickets(REQUEST, signal)).webtransport, null);
  s.status('open', 'wss');
  assert.equal(store.items.size, 0);
});

test("a session dials the page's URL ahead when its edge's WebTransport is remembered lost", async () => {
  const store = new Store();
  const clock = { now: 1_000_000 };
  const at = () => rememberingTickets(async () => ticket(), store, () => clock.now);
  // Not known to be lost: the race runs, with nothing ahead.
  const first = at();
  assert.equal(aheadOf(first), null);
  await first.tickets(REQUEST, signal);
  first.status('open', 'wss');
  // Lost within the hour: WSS alone, so the page's own URL is dialed ahead.
  assert.equal(aheadOf(at()), 'wss://salsa.example:8443/swp');
  page('http://localhost:8443');
  assert.equal(aheadOf(at()), null, 'another edge is its own');
  page('http://salsa.example:8443');
  assert.equal(aheadOf(at()), 'ws://salsa.example:8443/swp', 'ws: from a plain http: page');
  page();
  // The hour over, the race runs again.
  clock.now += REMEMBER_MS;
  assert.equal(aheadOf(at()), null);
});
