import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type OverlayPicture, echoShown } from './overlay.ts';

const plain = { fg: '#eee', bg: '#111' };
const bytes = (s: string): Uint8Array => Uint8Array.from(s, (c) => c.charCodeAt(0));
const cell = (col: number, text: string, more: Partial<{ row: number; fg: string; bg: string }> = {}) => ({ col, row: 2, text, ...plain, ...more });
/** `text` predicted from column 8 of row 2 (the third row), the cursor after it. */
const typed = (text: string, more: Partial<OverlayPicture> = {}): OverlayPicture => ({
  cells: [...text].map((ch, i) => cell(8 + i, ch === ' ' ? '' : ch)),
  underline: false,
  cursor: { col: 8 + text.length, row: 2 },
  ...more,
});

test('the echo of what the overlay shows changes no pixel', () => {
  // One key: its character at its place, then the cursor after it.
  assert.equal(echoShown(bytes('\x1b[3;9Hx\x1b[3;10H'), typed('x'), plain), true);
  // The first of two keys in flight: the cursor's new cell is under the second prediction.
  assert.equal(echoShown(bytes('\x1b[3;9Hx\x1b[3;10H'), typed('xy'), plain), true);
  // Both at once, a space among them, and the short forms of a place (column 1, row 1).
  assert.equal(echoShown(bytes('\x1b[3;9Ha b\x1b[3;12H'), typed('a b'), plain), true);
  const first: OverlayPicture = { cells: [{ col: 0, row: 0, text: 'q', ...plain }], underline: false, cursor: { col: 1, row: 0 } };
  assert.equal(echoShown(bytes('\x1b[Hq\x1b[1;2H'), first, plain), true);
  const second: OverlayPicture = { cells: [{ col: 0, row: 4, text: 'q', ...plain }], underline: false, cursor: { col: 1, row: 4 } };
  assert.equal(echoShown(bytes('\x1b[5Hq\x1b[5;2H'), second, plain), true);
  // Backspace's echo: a blank where the overlay shows one, the cursor on it.
  const erased: OverlayPicture = { cells: [cell(8, '')], underline: false, cursor: { col: 8, row: 2 } };
  assert.equal(echoShown(bytes('\x1b[3;9H \x1b[3;9H'), erased, plain), true);
});

test('anything else is drawn', () => {
  const echo = bytes('\x1b[3;9Hx\x1b[3;10H');
  assert.equal(echoShown(echo, null, plain), false, 'nothing is shown');
  assert.equal(echoShown(echo, typed('x', { underline: true }), plain), false, 'the echo takes the underline away');
  assert.equal(echoShown(echo, typed('y'), plain), false, 'another character');
  assert.equal(echoShown(bytes('\x1b[3;9HX\x1b[3;10H'), typed('x'), plain), false, 'the program echoed something else');
  assert.equal(echoShown(bytes('\x1b[3;8Hx\x1b[3;10H'), typed('x'), plain), false, 'another cell');
  assert.equal(echoShown(bytes('\x1b[4;9Hx\x1b[4;10H'), typed('x'), plain), false, 'another row');
  assert.equal(echoShown(bytes('\x1b[3;9Hxy\x1b[3;11H'), typed('x'), plain), false, 'more than is shown');
  assert.equal(echoShown(bytes('\x1b[3;9Hx\x1b[4H'), typed('x'), plain), false, 'the cursor goes elsewhere');
  assert.equal(echoShown(echo, { ...typed('x'), cells: [cell(8, 'x', { fg: '#f00' })] }, plain), false, 'shown in a colour of the cell');
  assert.equal(echoShown(echo, { ...typed('x'), cells: [cell(8, 'x', { bg: '#00f' })] }, plain), false, 'shown on a background of the cell');
  // Colours, an erase, a cursor's visibility or shape, a second run, a scroll, a title, bytes
  // above ASCII: not an echo and no more.
  for (const data of [
    '\x1b[3;9H\x1b[31mx\x1b[0m\x1b[3;10H',
    '\x1b[3;9Hx\x1b[K\x1b[3;10H',
    '\x1b[3;9Hx\x1b[3;10H\x1b[?25l',
    '\x1b[3;9Hx\x1b[3;10H\x1b[2 q',
    '\x1b[3;9Hx\x1b[5;1Hz\x1b[3;10H',
    '\x1b[3;9Hx\n\x1b[3;10H',
    '\x1b]2;t\x1b\\\x1b[3;9Hx\x1b[3;10H',
    '\x1b[3;9H\xc3\xa9\x1b[3;10H',
    'x\x1b[3;10H',
    '\x1b[3;10H',
    '',
  ]) {
    assert.equal(echoShown(bytes(data), typed('x'), plain), false, JSON.stringify(data));
  }
  // A long diff isn't looked at.
  const long = 'x'.repeat(60);
  assert.equal(echoShown(bytes(`\x1b[3;9H${long}\x1b[3;69H`), typed(long), plain), false);
});
