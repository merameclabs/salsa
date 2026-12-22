// The skipped lines' markers.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type BufferLines, gapAt, markerCount, markerLine } from './gaps.ts';

const buffer = (lines: string[]): BufferLines => ({ length: lines.length, line: (i) => lines[i] ?? '' });

test("a marker line's gap is found by its place among the markers, and one whose count differs finds none", () => {
  const b = buffer([
    '$ seq 1 300000',
    '1',
    '--- 1 line skipped ---',
    '3',
    '--- 10 lines skipped ---',
    '14',
    '--- 5 lines skipped ---',
    '20',
    '$ ',
  ]);
  const gaps = [
    { first: 1, count: 1 },
    { first: 3, count: 10 },
    { first: 14, count: 5 },
  ];
  // The newest marker is the newest gap; each older one the gap before.
  assert.deepEqual(gapAt(b, gaps, 6), { first: 14, count: 5 });
  assert.deepEqual(gapAt(b, gaps, 4), { first: 3, count: 10 });
  assert.deepEqual(gapAt(b, gaps, 2), { first: 1, count: 1 });
  // A line that isn't a marker finds nothing to say.
  assert.equal(gapAt(b, gaps, 5), undefined);
  assert.equal(gapAt(b, gaps, 0), undefined);
  // A marker whose count differs from its gap's, or with no gap the session received, finds none.
  assert.equal(gapAt(b, [{ first: 3, count: 10 }, { first: 14, count: 6 }], 6), null);
  assert.equal(gapAt(b, [{ first: 14, count: 5 }], 4), null);
  assert.equal(gapAt(b, [], 6), null);
  // The k-th newest marker's line.
  assert.equal(markerLine(b, 0), 6);
  assert.equal(markerLine(b, 2), 2);
  assert.equal(markerLine(b, 3), null);
  // Markers are exact: singular and plural agree with the count, and nothing else is one.
  assert.equal(markerCount('--- 1 line skipped ---'), 1);
  assert.equal(markerCount('--- 29777 lines skipped ---'), 29777);
  for (const text of ['--- 1 lines skipped ---', '--- 2 line skipped ---', '--- 0 lines skipped ---', ' --- 5 lines skipped ---']) {
    assert.equal(markerCount(text), null, text);
  }
});
