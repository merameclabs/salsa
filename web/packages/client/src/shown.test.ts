// The same cases as crates/salsa-edge/src/visible.rs.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { shown } from './shown.ts';

test('what hides in an agent’s words is written out', () => {
  for (const [text, want] of [
    ['ls -l\n\tcat a', 'ls -l\n\tcat a'],
    ['a\r\nb\rc', 'a\nb[U+d]c'],
    ['pay 10\u202e001 now', 'pay 10[U+202e]001 now'],
    ['rm\u200b -rf\u00a0/x\u001b[2K', 'rm[U+200b] -rf[U+a0]/x[U+1b][2K'],
    ['tag\u{e0041}', 'tag[U+e0041]'],
    ['end  \nof\t', 'end[2 blank]\nof[1 blank]'],
    ['a\n\nb\n\n\nc', 'a\n\nb\n\n\nc'],
    ['yes\n\n\n\n\nbut not this', 'yes\n[5 line breaks]\nbut not this'],
    ['a                         b', 'a[25 blank]b'],
    ['Grüße, 東京 👍 é', 'Grüße, 東京 👍 é'],
    ['', ''],
  ] as const) {
    assert.equal(shown(text), want, JSON.stringify(text));
  }
});
