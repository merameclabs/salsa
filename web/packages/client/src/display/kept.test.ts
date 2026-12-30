import assert from 'node:assert/strict';
import test from 'node:test';

import { Pictures } from './kept.ts';

test('a picture is found as it was when it was asked for, not as it is once the worker comes to it', () => {
  const shown = new Pictures<string>();
  assert.equal(shown.asOf(5), null);
  shown.keep(10, 'empty field', 100);
  shown.keep(20, 'typed', 100);
  assert.equal(shown.asOf(15), 'empty field');
  // Drawn within the millisecond of the act: it may be what came of it.
  assert.equal(shown.asOf(20), 'empty field');
  assert.equal(shown.asOf(21), 'typed');
  // From before any that is kept: not known, never guessed.
  assert.equal(shown.asOf(10), null);
  shown.clear();
  assert.equal(shown.asOf(99), null);
});

test('few pictures are kept, and fewer large ones, the newest always', () => {
  const gone: number[] = [];
  const shown = new Pictures<number>((p) => gone.push(p));
  for (let i = 0; i < 26; i++) shown.keep(i, i, 100);
  assert.deepEqual(gone, [0, 1]);
  shown.clear();
  assert.equal(gone.length, 26);
  const large = new Pictures<number>();
  for (let i = 0; i < 4; i++) large.keep(i, i, 40 << 20);
  assert.equal(large.asOf(2), null);
  assert.equal(large.asOf(3), 2);
  large.keep(9, 9, 200 << 20);
  assert.equal(large.asOf(10), 9);
});
