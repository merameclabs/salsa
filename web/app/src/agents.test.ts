// A service principal's files (Agents' access): the server's URL, the agent file, the PEM and the key.

import assert from 'node:assert/strict';
import { createPublicKey, createPrivateKey, sign, verify } from 'node:crypto';
import { test } from 'node:test';

import { agentFile, fileNames, makeKey, pem, publicJwk, roleInvalid, rolesOf, serverUrl } from './agents.ts';

test("the agent file's URL always has a port, as salsa needs", () => {
  assert.equal(serverUrl({ protocol: 'https:', hostname: 'localhost', port: '8446' }), 'https://localhost:8446');
  assert.equal(serverUrl({ protocol: 'https:', hostname: 'salsa.example', port: '' }), 'https://salsa.example:443');
  // URL's hostname keeps an IPv6 address's brackets; one without them gets them.
  assert.equal(serverUrl({ protocol: 'https:', hostname: '[::1]', port: '9' }), 'https://[::1]:9');
  assert.equal(serverUrl({ protocol: 'https:', hostname: '::1', port: '9' }), 'https://[::1]:9');
});

test('the agent file names the key beside it, and a CA file only when one is given', () => {
  assert.deepEqual(fileNames('build-bot'), { agent: 'build-bot-agent.json', key: 'build-bot-key.pem' });
  assert.deepEqual(JSON.parse(agentFile('https://h:1', 'build-bot', '')), {
    url: 'https://h:1',
    principal: 'build-bot',
    key_file: 'build-bot-key.pem',
  });
  assert.deepEqual(JSON.parse(agentFile('https://h:1', 'build-bot', '  /etc/salsa/ca.pem ')), {
    url: 'https://h:1',
    principal: 'build-bot',
    key_file: 'build-bot-key.pem',
    ca_file: '/etc/salsa/ca.pem',
  });
  assert.ok(agentFile('https://h:1', 'b', '').endsWith('}\n'));
});

test('PEM is base64 in lines of 64 between its labels', () => {
  const der = new Uint8Array(100).map((_, i) => i);
  const text = pem(der);
  const lines = text.trimEnd().split('\n');
  assert.equal(lines[0], '-----BEGIN PRIVATE KEY-----');
  assert.equal(lines.at(-1), '-----END PRIVATE KEY-----');
  assert.deepEqual(lines.slice(1, -1).map((l) => l.length), [64, 64, 8]);
  assert.deepEqual(Buffer.from(lines.slice(1, -1).join(''), 'base64'), Buffer.from(der));
});

test("a key the browser makes: its public JWK alone is sent, and the PEM is that key's private half", async () => {
  const made = await makeKey();
  assert.deepEqual(Object.keys(made.jwk).sort(), ['crv', 'kty', 'x', 'y']);
  assert.equal(made.jwk.kty, 'EC');
  assert.equal(made.jwk.crv, 'P-256');
  assert.match(made.jwk.x, /^[A-Za-z0-9_-]{43}$/);
  assert.match(made.jwk.y, /^[A-Za-z0-9_-]{43}$/);
  // The PEM is a PKCS#8 key whose signatures the JWK verifies: the pair salsa reads.
  const key = createPrivateKey({ key: made.pem, format: 'pem' });
  assert.equal(key.asymmetricKeyType, 'ec');
  const signature = sign('sha256', Buffer.from('salsa'), key);
  assert.ok(verify('sha256', Buffer.from('salsa'), createPublicKey({ key: { ...made.jwk }, format: 'jwk' }), signature));
  assert.throws(() => publicJwk({ kty: 'RSA', n: 'x', e: 'AQAB' }), /P-256/);
});

test('roles are split on spaces and commas, each once', () => {
  assert.deepEqual(rolesOf(' ops, lab  ops,,prod '), ['ops', 'lab', 'prod']);
  assert.deepEqual(rolesOf(''), []);
});

test("one role's field error is told in words, the list's isn't", () => {
  assert.equal(roleInvalid('/roles/0'), true);
  assert.equal(roleInvalid('/roles/12'), true);
  assert.equal(roleInvalid('/roles'), false);
  assert.equal(roleInvalid('/jwk/x'), false);
  assert.equal(roleInvalid('/roles/0/x'), false);
});
