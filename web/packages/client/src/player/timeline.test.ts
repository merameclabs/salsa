import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MORE, currentRow, rowText } from './timeline.ts';
import type { TimelineEntry } from './types.ts';

const call = (tMs: number, n: number, tool: string, status: number | null): TimelineEntry => ({
  tMs,
  kind: 'call',
  call: n,
  tool,
  status,
  text: null,
});
const mark = (tMs: number, text: string): TimelineEntry => ({ tMs, kind: 'mark', call: null, tool: null, status: null, text });

test('timeline rows show the time, the call, its tool and status, and the marks', () => {
  const items: TimelineEntry[] = [
    call(0, 1, 'session_open', 200),
    call(1999, 2, 'observe', 200),
    mark(61_000, 'input paused: the recording was 10 s behind'),
    call(62_500, 3, 'act', 503),
    call(700_000, 4, 'act', null),
  ];
  assert.deepEqual(items.map(rowText), [
    '0:00 · #1 session_open · 200',
    '0:01 · #2 observe · 200',
    '1:01 · input paused: the recording was 10 s behind',
    '1:02 · #3 act · 503',
    '11:40 · #4 act · …',
  ]);
  assert.equal(MORE, '… more not listed');
  // The current row: the newest at or before the position.
  assert.equal(currentRow(items, -1), -1);
  assert.equal(currentRow(items, 0), 0);
  assert.equal(currentRow(items, 1998), 0);
  assert.equal(currentRow(items, 1999), 1);
  assert.equal(currentRow(items, 10 ** 9), 4);
  assert.equal(currentRow([], 5), -1);
});
