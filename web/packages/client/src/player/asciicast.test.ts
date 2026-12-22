import assert from 'node:assert/strict';
import { test } from 'node:test';

import { clock, parseCast, resizeOf } from './asciicast.ts';

const HEADER = '{"version":2,"width":80,"height":24,"timestamp":1793966400,"title":"dev-ssh · s-1","env":{"TERM":"xterm-256color"}}';

test('a cast parses into its header and events, in milliseconds', () => {
  const cast = parseCast(`${HEADER}\n[0.0001,"o","$ "]\n[1,"r","100x30"]\n[1.4,"i","\\r"]\n[1.5,"m","input resumed"]\n[2,"x","?"]\n`);
  assert.deepEqual(cast.header, { version: 2, width: 80, height: 24, timestamp: 1793966400, title: 'dev-ssh · s-1' });
  assert.deepEqual(
    cast.events.map((e) => [e.ms, e.code, e.data]),
    [
      [0.1, 'o', '$ '],
      [1000, 'r', '100x30'],
      [1400, 'i', '\r'],
      [1500, 'm', 'input resumed'],
    ],
  );
  assert.deepEqual(parseCast(HEADER).events, []);
});

test('malformed casts are refused', () => {
  for (const bad of [
    '',
    '[]',
    '{"version":1,"width":80,"height":24}',
    '{"version":2,"width":0,"height":24}',
    '{"version":2,"width":80}',
    `${HEADER}\n[1,"o"]`,
    `${HEADER}\n{"t":1}`,
    `${HEADER}\n[2,"o","a"]\n[1,"o","b"]`,
    `${HEADER}\nnot json`,
  ]) {
    assert.throws(() => parseCast(bad), Error, bad);
  }
});

test('resizes and clocks', () => {
  assert.deepEqual(resizeOf('100x30'), { cols: 100, rows: 30 });
  assert.equal(resizeOf('0x30'), null);
  assert.equal(resizeOf('100 x 30'), null);
  assert.equal(clock(0), '0:00');
  assert.equal(clock(61_999), '1:01');
  assert.equal(clock(600_000), '10:00');
});
