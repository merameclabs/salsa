// Tests of rig.mjs's pure part, the browser's arguments: `node --test bench/rig.test.mjs` (the
// check bench.frames runs it with frames.test.mjs). The browser itself is `bench/run smoke`'s to
// try.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PRODUCTS, PROTOCOLS, launchArgs } from './rig.mjs';

test('the window is the viewport, the products\' names go to the link\'s address, and the certificates are trusted by key', () => {
  const args = launchArgs({ viewport: { width: 1280, height: 800 }, resolve: { localhost: '10.77.0.1' } });
  assert.deepEqual(args, ['--window-size=1280,800', '--host-resolver-rules=MAP localhost 10.77.0.1']);
  assert.deepEqual(launchArgs({ viewport: { width: 800, height: 600 } }), ['--window-size=800,600']);
  assert.deepEqual(launchArgs({ viewport: { width: 800, height: 600 }, trust_spki: ['aaa=', 'bbb='] }), [
    '--window-size=800,600',
    '--ignore-certificate-errors-spki-list=aaa=,bbb=',
  ]);
  assert.deepEqual(
    launchArgs({ viewport: { width: 1, height: 1 }, resolve: { a: '1.1.1.1', b: '2.2.2.2' } })[1],
    '--host-resolver-rules=MAP a 1.1.1.1, MAP b 2.2.2.2',
  );
});

test('both products are opened and read through the same members', () => {
  assert.deepEqual(Object.keys(PRODUCTS), ['salsa', 'guacamole']);
  assert.deepEqual(PROTOCOLS, ['ssh', 'vnc', 'rdp']);
  const members = ['home', 'signIn', 'signedOut', 'link', 'region', 'ready', 'failed', 'info'];
  for (const p of Object.values(PRODUCTS)) assert.deepEqual(Object.keys(p), members);
});
