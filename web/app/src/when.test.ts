// A time as a person reads it, and its two parts.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ago, when, whenParts } from './when.ts';

test("a time's parts are its day and its hour, which make the whole", () => {
  const at = '2026-11-29T14:41:00Z';
  const parts = whenParts(at);
  assert.equal(parts.join(''), when(at));
  assert.equal(parts.length, 2);
  assert.match(parts[1] ?? '', /\d/);
  assert.deepEqual(whenParts('not a time'), ['not a time']);
});

test('a time ago is said in its largest whole unit, now under ten seconds and for a time ahead', () => {
  const rtf = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
  const now = Date.parse('2026-12-01T12:00:00Z');
  const before = (seconds: number) => new Date(now - seconds * 1000).toISOString();
  assert.equal(ago(before(0), now), rtf.format(0, 'second'));
  assert.equal(ago(before(9), now), rtf.format(0, 'second'));
  assert.equal(ago(before(-30), now), rtf.format(0, 'second'));
  assert.equal(ago(before(42), now), rtf.format(-42, 'second'));
  assert.equal(ago(before(60), now), rtf.format(-1, 'minute'));
  assert.equal(ago(before(59 * 60 + 59), now), rtf.format(-59, 'minute'));
  assert.equal(ago(before(5 * 3600 + 1800), now), rtf.format(-5, 'hour'));
  assert.equal(ago(before(36 * 3600), now), rtf.format(-1, 'day'));
  assert.equal(ago(before(15 * 86_400), now), rtf.format(-2, 'week'));
  assert.equal(ago(before(400 * 86_400), now), rtf.format(-1, 'year'));
  assert.equal(ago('not a time', now), 'not a time');
});
