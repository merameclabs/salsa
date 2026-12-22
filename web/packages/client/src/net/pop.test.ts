// testdata/swp/pop.json through pop.ts, on Node's WebCrypto: the TypeScript half of the Rust test
// pop_vectors_verify.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { fromBase64url, generatePopKey, popInput, publicJwk, signPop, thumbprint, verifyPop, type PopJwk } from './pop.ts';

interface PopCase {
  name: string;
  jwk: PopJwk;
  jkt: string;
  nonce: string;
  ticket: string;
  edge: string;
  transport: string;
  input: string;
  signature: string;
  valid: boolean;
}

const VECTORS = new URL('../../../../../testdata/swp/pop.json', import.meta.url);
const { cases } = JSON.parse(readFileSync(VECTORS, 'utf8')) as { cases: PopCase[] };

test('the PoP input, the thumbprint and the signature check agree with testdata/swp/pop.json', async () => {
  assert.equal(cases.length, 4);
  for (const c of cases) {
    assert.equal(await popInput(fromBase64url(c.nonce), c.ticket, c.edge, c.transport), c.input, c.name);
    assert.equal(await thumbprint(c.jwk), c.jkt, c.name);
    assert.equal(await verifyPop(c.jwk, c.input, fromBase64url(c.signature)), c.valid, c.name);
  }
});

test('a page key signs what its public JWK verifies, and its private half stays inside', async () => {
  const pair = await generatePopKey();
  assert.equal(pair.privateKey.extractable, false);
  await assert.rejects(crypto.subtle.exportKey('pkcs8', pair.privateKey), { name: 'InvalidAccessError' });
  const jwk = await publicJwk(pair.publicKey);
  assert.deepEqual(Object.keys(jwk), ['kty', 'crv', 'x', 'y']);
  const signature = await signPop(pair.privateKey, 'input');
  assert.equal(signature.length, 64);
  assert.equal(await verifyPop(jwk, 'input', signature), true);
  assert.equal(await verifyPop(jwk, 'other', signature), false);
});
