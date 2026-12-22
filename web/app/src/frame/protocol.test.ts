// The iframe page's messages: what the frame takes from its host,
// and the ticket it connects with.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { closedStatus, elementFor, frameTicket, leaseMessage, parseHostMessage } from './protocol.ts';

test("the frame takes its host's messages, and ignores anything else", () => {
  assert.deepEqual(parseHostMessage({ type: 'salsa:open', target: 'dev-ssh', kind: 'ssh' }), { type: 'salsa:open', target: 'dev-ssh', kind: 'ssh' });
  assert.deepEqual(parseHostMessage({ type: 'salsa:play', recording: 's-1', kind: 'agent', extra: 1 }), { type: 'salsa:play', recording: 's-1', kind: 'agent' });
  assert.deepEqual(parseHostMessage({ type: 'salsa:close' }), { type: 'salsa:close' });
  assert.deepEqual(parseHostMessage({ type: 'salsa:hello', extra: 1 }), { type: 'salsa:hello' });
  const handle = `sh-${'0'.repeat(24)}`;
  assert.deepEqual(parseHostMessage({ type: 'salsa:watch', session: handle, target: 'dev-vnc' }), { type: 'salsa:watch', session: handle });
  const ticket = { ticket: 't', url: 'wss://salsa.example/swp', edge: 'e', webtransport: null };
  assert.deepEqual(parseHostMessage({ type: 'salsa:ticket', id: 3, ticket }), { type: 'salsa:ticket', id: 3, ticket, error: null });
  assert.deepEqual(parseHostMessage({ type: 'salsa:ticket', id: 4, error: { code: 'forbidden', message: 'no' } }), {
    type: 'salsa:ticket',
    id: 4,
    ticket: null,
    error: { code: 'forbidden', message: 'no' },
  });
  assert.deepEqual(parseHostMessage({ type: 'salsa:ticket', id: 4, error: { code: 'forbidden' } }), {
    type: 'salsa:ticket',
    id: 4,
    ticket: null,
    error: { code: 'forbidden', message: 'forbidden' },
  });
  const body = new ArrayBuffer(2);
  assert.deepEqual(parseHostMessage({ type: 'salsa:bytes', id: 0, status: 200, body, contentType: 'application/x-asciicast' }), {
    type: 'salsa:bytes',
    id: 0,
    status: 200,
    body,
    contentType: 'application/x-asciicast',
  });
  assert.equal(parseHostMessage({ type: 'salsa:bytes', id: 0, status: 404, body: null })?.type, 'salsa:bytes');
  for (const junk of [
    null,
    'salsa:open',
    [],
    {},
    { type: 'salsa:open', target: 'dev-ssh', kind: 'telnet' },
    { type: 'salsa:open', target: '', kind: 'ssh' },
    { type: 'salsa:open', target: 'x'.repeat(129), kind: 'ssh' },
    { type: 'salsa:play', recording: 's-1', kind: 'video' },
    { type: 'salsa:watch' },
    { type: 'salsa:watch', session: '' },
    { type: 'salsa:watch', session: 7 },
    { type: 'salsa:watch', session: 'x'.repeat(129) },
    { type: 'salsa:lease', session: 'sh-1', state: 'agent' },
    { type: 'salsa:ticket', id: -1, ticket },
    { type: 'salsa:ticket', id: 1.5, ticket },
    { type: 'salsa:ticket', id: 1, error: 'refused' },
    { type: 'salsa:bytes', id: 1, status: 200, body: 'text' },
    { type: 'salsa:ready' },
  ]) {
    assert.equal(parseHostMessage(junk), null, JSON.stringify(junk));
  }
});

test('a target opens in the element of its kind', () => {
  assert.equal(elementFor('ssh'), 'terminal');
  assert.equal(elementFor('vnc'), 'desktop');
  assert.equal(elementFor('rdp'), 'desktop');
});

test("the frame connects to its own origin's /swp/embed, whatever the ticket's url says", () => {
  const ticket = { ticket: 't', url: 'wss://elsewhere.example/swp', edge: 'e', webtransport: { certificate_hashes: [] } };
  assert.deepEqual(frameTicket(ticket, { host: 'salsa.example:8443' }), { ...ticket, url: 'wss://salsa.example:8443/swp/embed' });
  // A frame on plain http (Salsa's quick start on http://localhost): ws, to its own origin.
  assert.deepEqual(frameTicket(ticket, { host: 'localhost:8443', protocol: 'http:' }), { ...ticket, url: 'ws://localhost:8443/swp/embed' });
  assert.deepEqual(frameTicket(ticket, { host: 'salsa.example', protocol: 'https:' }), { ...ticket, url: 'wss://salsa.example/swp/embed' });
  assert.equal(frameTicket(null, { host: 'h' }), null);
  assert.equal(frameTicket('t', { host: 'h' }), 't');
});

test("a ticket that names the session's node's own URL connects the frame straight to its /swp/embed, falling back to the frame's own", () => {
  // The ticket's `url` is the node's `/swp`, its `fallback_url` the instance's;
  // from the frame, both are the endpoint that takes embed tickets from Salsa's own pages.
  const ticket = {
    ticket: 't',
    url: 'wss://n3.salsa.example:8443/swp',
    fallback_url: 'wss://salsa.example/swp',
    edge: 'e',
    webtransport: { certificate_hashes: ['h3'] },
  };
  assert.deepEqual(frameTicket(ticket, { host: 'salsa.example', protocol: 'https:' }), {
    ...ticket,
    url: 'wss://n3.salsa.example:8443/swp/embed',
    fallback_url: 'wss://salsa.example/swp/embed',
  });
  // No fallback (a session on no node with a URL of its own): the frame's own, and a null
  // `fallback_url` stays null.
  const plain = { ...ticket, fallback_url: null };
  assert.deepEqual(frameTicket(plain, { host: 'salsa.example' }), { ...plain, url: 'wss://salsa.example/swp/embed' });
  // A `url` that isn't one: the frame's own, with no fallback to race.
  const broken = { ...ticket, url: 'not a url' };
  assert.deepEqual(frameTicket(broken, { host: 'salsa.example' }), { ...broken, url: 'wss://salsa.example/swp/embed' });
});

test('the frame reports an element it stops showing as closed, of its session or recording', () => {
  assert.deepEqual(closedStatus('terminal', 's-1'), { type: 'salsa:status', element: 'terminal', status: 'closed', session: 's-1', error: null, path: null });
  assert.deepEqual(closedStatus('desktop', null), { type: 'salsa:status', element: 'desktop', status: 'closed', session: null, error: null, path: null });
  assert.deepEqual(closedStatus('player', 'r-1'), { type: 'salsa:status', element: 'player', status: 'closed', session: 'r-1', error: null, path: null });
});

test("the frame passes a watched session's lease on as the element said it", () => {
  assert.deepEqual(leaseMessage('sh-1', { state: 'agent', request: null }), { type: 'salsa:lease', session: 'sh-1', state: 'agent', request: null });
  const request = { kind: 'captcha', reason: '<b>stuck</b>' };
  assert.deepEqual(leaseMessage('sh-1', { state: 'paused', request }), { type: 'salsa:lease', session: 'sh-1', state: 'paused', request });
});

test("a host's theme is custom properties by name, each a short string", () => {
  const properties = { '--salsa-background': '#102030', '--salsa-terminal-bright-red': 'rgb(255 0 0)' };
  assert.deepEqual(parseHostMessage({ type: 'salsa:theme', properties }), { type: 'salsa:theme', properties, ignored: [] });
  assert.deepEqual(parseHostMessage({ type: 'salsa:theme', properties: {} }), { type: 'salsa:theme', properties: {}, ignored: [] });
  // Not an object of them, or too many: no theme.
  for (const properties of [undefined, null, [], 'x']) {
    assert.equal(parseHostMessage({ type: 'salsa:theme', properties }), null, JSON.stringify(properties));
  }
  const many = Object.fromEntries(Array.from({ length: 65 }, (_, i) => [`--salsa-p${i}`, 'red']));
  assert.equal(parseHostMessage({ type: 'salsa:theme', properties: many }), null);
  // An entry that isn't a --salsa- property's name (a camelCase slip among them), or whose value
  // isn't a short string, is ignored by itself, and named; the others are taken.
  const bad = {
    color: 'red',
    '--salsa-x;': 'red',
    '--Salsa-x': 'red',
    '--salsa-terminal-brightRed': '#ff0000',
    '--salsa-number': 1,
    '--salsa-long': 'x'.repeat(129),
  };
  assert.deepEqual(parseHostMessage({ type: 'salsa:theme', properties: { '--salsa-background': '#00ff00', ...bad } }), {
    type: 'salsa:theme',
    properties: { '--salsa-background': '#00ff00' },
    ignored: Object.keys(bad),
  });
});
