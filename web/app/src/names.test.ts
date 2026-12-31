import assert from 'node:assert/strict';
import { test } from 'node:test';

import { NAME, splitList, splitOnce } from './names.ts';

test('a name is lower-case letters, digits and hyphens, at most 63, and starts with none of the hyphens', () => {
  for (const ok of ['my-app', 'a', '0', 'a'.repeat(63)]) assert.ok(NAME.test(ok), ok);
  for (const bad of ['', 'My-app', '-app', 'a'.repeat(64), 'https://app.example/cimd', 'a_b']) assert.ok(!NAME.test(bad), bad);
});

test('a typed list is its items, by white space or commas, in order; once each where asked', () => {
  assert.deepEqual(splitList(' ops, lab  ops,,prod '), ['ops', 'lab', 'ops', 'prod']);
  assert.deepEqual(splitList(''), []);
  assert.deepEqual(splitOnce(' ops, lab  ops,,prod '), ['ops', 'lab', 'prod']);
  assert.deepEqual(splitOnce(' change_id, service  change_id\n'), ['change_id', 'service']);
  assert.deepEqual(splitOnce(' https://a.example/cb,https://b.example/cb\nhttps://a.example/cb  '), ['https://a.example/cb', 'https://b.example/cb']);
  assert.deepEqual(splitOnce('   '), []);
  assert.deepEqual(splitOnce(''), []);
});
