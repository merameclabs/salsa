// A search's longest text: bytes of UTF-8, trimmed, as the server counts them.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { SEARCH_MOST_BYTES, searchTooLong } from './search.ts';

test('a search is too long past 128 bytes of UTF-8, trimmed, not 128 characters', () => {
  assert.equal(SEARCH_MOST_BYTES, 128);
  assert.equal(searchTooLong(''), false);
  assert.equal(searchTooLong('a'.repeat(128)), false);
  assert.equal(searchTooLong('a'.repeat(129)), true);
  // Trimmed as it is asked: spaces around it don't count.
  assert.equal(searchTooLong(`  ${'a'.repeat(128)}  `), false);
  // Three bytes a character: 42 are 126 bytes, 43 are 129.
  assert.equal(searchTooLong('漢'.repeat(42)), false);
  assert.equal(searchTooLong('漢'.repeat(43)), true);
  // Four bytes an emoji (two UTF-16 units): 32 are 128 bytes, 33 are 132.
  assert.equal(searchTooLong('😀'.repeat(32)), false);
  assert.equal(searchTooLong('😀'.repeat(33)), true);
});
