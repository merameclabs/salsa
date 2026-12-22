// What a ticket's URL may be (`dialable`): `wss:` anywhere; `ws:` only from a page on plain `http:`
// to a loopback host, as Salsa's quick start serves http://localhost.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { checkTicket, dialable } from './tickets.ts';

const http = { protocol: 'http:' };
const https = { protocol: 'https:' };

test('wss: is dialable from any page, ws: only to loopback from a plain-http page', () => {
  assert.equal(dialable(new URL('wss://salsa.example/swp'), https), true);
  assert.equal(dialable(new URL('wss://salsa.example/swp'), undefined), true);
  for (const url of ['ws://localhost:8443/swp', 'ws://127.0.0.1:8443/swp', 'ws://[::1]:8443/swp']) {
    assert.equal(dialable(new URL(url), http), true, url);
    assert.equal(dialable(new URL(url), https), false, url);
    assert.equal(dialable(new URL(url), undefined), false, url);
  }
  for (const url of ['ws://salsa.example/swp', 'ws://localhost.salsa.example/swp', 'ws://10.0.0.1/swp', 'https://localhost/swp']) {
    assert.equal(dialable(new URL(url), http), false, url);
  }
});

test('checkTicket takes a ws: loopback URL only on a plain-http page', () => {
  const ticket = { ticket: 't', url: 'ws://localhost:8443/swp', edge: 'e-1', webtransport: null };
  // Node has no location: as from an https page, it is refused.
  assert.equal(checkTicket(ticket), null);
  const g = globalThis as { location?: unknown };
  const before = Object.getOwnPropertyDescriptor(g, 'location');
  Object.defineProperty(g, 'location', { value: http, configurable: true });
  try {
    assert.deepEqual(checkTicket(ticket), { ticket: 't', url: 'ws://localhost:8443/swp', fallback: null, edge: 'e-1', hashes: [] });
    assert.equal(checkTicket({ ...ticket, url: 'ws://salsa.example/swp' }), null);
  } finally {
    if (before) Object.defineProperty(g, 'location', before);
    else delete g.location;
  }
});

test("checkTicket takes a fallback_url beside a node's own URL, dialable as the url must be", () => {
  const ticket = {
    ticket: 't',
    url: 'wss://n3.salsa.example/swp',
    fallback_url: 'wss://salsa.example/swp',
    edge: 'e-1',
    webtransport: { certificate_hashes: ['ab'.repeat(32)] },
  };
  assert.deepEqual(checkTicket(ticket), {
    ticket: 't',
    url: 'wss://n3.salsa.example/swp',
    fallback: 'wss://salsa.example/swp',
    edge: 'e-1',
    hashes: ['ab'.repeat(32)],
  });
  assert.equal(checkTicket({ ...ticket, fallback_url: null })?.fallback, null);
  for (const bad of ['ws://salsa.example/swp', 'not a url', 7, 'https://salsa.example/swp']) {
    assert.equal(checkTicket({ ...ticket, fallback_url: bad }), null, String(bad));
  }
});
