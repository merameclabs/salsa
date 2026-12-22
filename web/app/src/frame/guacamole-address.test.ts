// Guacamole's addresses as the iframe page reads them: the client
// ID and the credential, and what the page opens for them.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { choose, clientIdentifier, guacamoleAddress, withoutCredential } from './guacamole-address.ts';

/** Guacamole's `ClientIdentifier.toString`: base64 of the identifier, type and data source. */
const id = (name: string, type = 'c', source = 'json') => btoa(String.fromCharCode(...new TextEncoder().encode([name, type, source].join('\0'))));

test("the page reads Guacamole's client address and its token, from the hash or the query", () => {
  const web = id('Web 1');
  assert.deepEqual(guacamoleAddress({ search: '', hash: `#/client/${web}?token=T1` }), { client: web, token: 'T1', data: null });
  assert.deepEqual(guacamoleAddress({ search: '', hash: '#/?token=T2' }), { client: null, token: 'T2', data: null });
  assert.deepEqual(guacamoleAddress({ search: '?data=B%2B1', hash: '#/' }), { client: null, token: null, data: 'B+1' });
  assert.deepEqual(guacamoleAddress({ search: '?token=Q', hash: '#/?token=H' }), { client: null, token: 'H', data: null });
  // An ID with base64's `=` and `+`, escaped or not.
  const padded = id('a');
  assert.ok(padded.endsWith('='));
  assert.equal(guacamoleAddress({ search: '', hash: `#/client/${encodeURIComponent(padded)}?token=T` }).client, padded);
  assert.deepEqual(guacamoleAddress({ search: '', hash: '' }), { client: null, token: null, data: null });
  // The address left in the browser has no credential.
  const base = 'https://salsa.example/guacamole/';
  assert.equal(withoutCredential({ client: web, token: 'T', data: null }, `${base}#/client/${web}?token=T`), `${base}#/client/${encodeURIComponent(web)}`);
  assert.equal(withoutCredential({ client: null, token: 'T', data: 'B' }, `${base}#/?token=T&data=B`), `${base}#/`);
  // A credential in the page's own query goes too, and the query's other parameters stay.
  assert.equal(withoutCredential({ client: null, token: null, data: 'B' }, `${base}?data=B&lang=en#/`), `${base}?lang=en#/`);
  assert.equal(withoutCredential({ client: null, token: 'Q', data: null }, `${base}?token=Q#/`), `${base}#/`);
});

test('a client ID is the identifier, its type and its data source', () => {
  assert.deepEqual(clientIdentifier(id('Web 1')), { name: 'Web 1', type: 'c', dataSource: 'json' });
  assert.deepEqual(clientIdentifier(id('Büro')), { name: 'Büro', type: 'c', dataSource: 'json' });
  assert.deepEqual(clientIdentifier(id('ops', 'g', 'mysql')), { name: 'ops', type: 'g', dataSource: 'mysql' });
  // Not base64: the string itself, as Guacamole's page reads it.
  assert.deepEqual(clientIdentifier('not base64!'), { name: 'not base64!', type: 'c', dataSource: 'json' });
});

test("the page opens the connection the address names, or the one, or lists several, and refuses another's", () => {
  const web = { target: 'gj-1-web-1', kind: 'ssh' } as const;
  const desk = { target: 'gj-1-desk', kind: 'vnc' } as const;
  assert.deepEqual(choose(null, { 'Web 1': web }), { open: 'Web 1' });
  assert.deepEqual(choose(null, { 'Web 1': web, Desk: desk }), { list: ['Desk', 'Web 1'] });
  assert.deepEqual(choose(id('Desk'), { 'Web 1': web, Desk: desk }), { open: 'Desk' });
  assert.deepEqual(choose(id('Other'), { 'Web 1': web }), { refused: { key: 'guacamole.refused.unknown', params: { name: 'Other' } } });
  assert.deepEqual(choose(id('Bad'), { 'Web 1': web }, { Bad: 'no host-key' }), {
    refused: { key: 'guacamole.refused.connection', params: { name: 'Bad', why: 'no host-key' } },
  });
  assert.deepEqual(choose(id('Web 1', 'g'), { 'Web 1': web }), { refused: { key: 'guacamole.refused.group', params: {} } });
  assert.deepEqual(choose(id('Web 1', 'c', 'mysql'), { 'Web 1': web }), {
    refused: { key: 'guacamole.refused.source', params: { source: 'mysql' } },
  });
  assert.deepEqual(choose(null, {}, { Bad: 'no host-key' }), { refused: { key: 'guacamole.refused.none', params: { why: 'Bad: no host-key' } } });
});
