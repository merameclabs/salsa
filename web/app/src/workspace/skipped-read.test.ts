// What the skipped-lines dialog shows after a page of `recording_lines`
// (an incomplete page keeps More).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { answered, moreShown } from './skipped-read.ts';

test('a complete page shows its lines, and More while the gap has more', () => {
  assert.deepEqual(answered([], { lines: ['1', '2'], complete: true }, 5), {
    state: 'ready',
    lines: ['1', '2'],
    more: true,
    incomplete: false,
  });
  assert.deepEqual(answered(['1', '2'], { lines: ['3', null, '5'], complete: true }, 5), {
    state: 'ready',
    lines: ['1', '2', '3', null, '5'],
    more: false,
    incomplete: false,
  });
});

test("a page the recording doesn't reach yet says so and keeps More, even with no lines", () => {
  assert.deepEqual(answered([], { lines: [], complete: false }, 3), {
    state: 'ready',
    lines: [],
    more: true,
    incomplete: true,
  });
  assert.deepEqual(answered(['1'], { lines: ['2'], complete: false }, 3), {
    state: 'ready',
    lines: ['1', '2'],
    more: true,
    incomplete: true,
  });
});

test('More stays while the page it asked for loads or fails, so its focus stays in the dialog', () => {
  // The first page (or another gap's): no More until it answers.
  assert.equal(moreShown({ state: 'loading', lines: [], pressed: false }), false);
  assert.equal(moreShown({ state: 'error', lines: [], message: 'no', pressed: false }), false);
  // A press of More: it stays (busy) while the page loads, even after an incomplete page that
  // showed no lines, and stays to ask again if the page fails.
  assert.equal(moreShown({ state: 'loading', lines: ['1'], pressed: true }), true);
  assert.equal(moreShown({ state: 'loading', lines: [], pressed: true }), true);
  assert.equal(moreShown({ state: 'error', lines: ['1'], message: 'no', pressed: true }), true);
  // Answered: while the gap has more.
  assert.equal(moreShown(answered(['1'], { lines: ['2'], complete: true }, 3)), true);
  assert.equal(moreShown(answered(['1'], { lines: ['2'], complete: true }, 2)), false);
  assert.equal(moreShown({ state: 'ended' }), false);
});
