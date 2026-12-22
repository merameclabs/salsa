// The iframe page's words at Guacamole's addresses: why a
// connection didn't open, from its failure's code.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { en, t, why } from './en.ts';

test('a connection that never opened says why, in words for the codes a person can act on, and names any other', () => {
  assert.equal(why('auth_failed'), en['guacamole.why.auth_failed']);
  assert.match(t('guacamole.failed', { why: why('auth_failed') }), /^The connection could not be opened: the target refused the sign-in/);
  // Codes that share another's words.
  assert.equal(why('certificate_mismatch'), en['guacamole.why.host_key_mismatch']);
  assert.equal(why('forbidden'), en['guacamole.why.unknown_target']);
  assert.equal(why('at_capacity'), en['guacamole.why.busy']);
  // Any other, by its code; never a key of the catalogue's own, nor an object's.
  assert.equal(why('target_protocol'), 'it failed (target_protocol).');
  assert.equal(why('other'), 'it failed (other).');
  assert.equal(why('constructor'), 'it failed (constructor).');
  // Every word of the catalogue's failures has its own key.
  for (const [key, words] of Object.entries(en)) {
    if (key.startsWith('guacamole.why.')) assert.equal(why(key.slice('guacamole.why.'.length)), words);
  }
});
