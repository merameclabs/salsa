import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ECHO_WATCH_MAX, EchoWatch, type WatchedKey } from './echo-watch.ts';
import type { ScreenView } from './typeahead.ts';

/** A fake emulator screen: rows of text, and a cursor. */
class Screen implements ScreenView {
  rows: number;
  cols: number;
  cells: string[][];
  cursor = { x: 0, y: 0, visible: true };
  constructor(cols = 20, rows = 3) {
    this.cols = cols;
    this.rows = rows;
    this.cells = Array.from({ length: rows }, () => Array<string>(cols).fill(''));
  }
  cellText(col: number, row: number): string {
    return this.cells[row]![col]!;
  }
  /** Writes `text` at the cursor, as the program's echo would. */
  echo(text: string): void {
    for (const ch of text) {
      this.cells[this.cursor.y]![this.cursor.x] = ch;
      this.cursor.x += 1;
    }
  }
}

const press = (key: string, mods: Partial<WatchedKey> = {}): WatchedKey => ({ key, ctrl: false, alt: false, meta: false, ...mods });

/** A watch at a prompt `$ ` on row 0. */
function setup(): { w: EchoWatch<string>; s: Screen } {
  const s = new Screen();
  s.echo('$ ');
  return { w: new EchoWatch<string>(), s };
}

test('an unnumbered key is echoed when its cell shows it, keys typed ahead of their echo in the cells after', () => {
  const { w, s } = setup();
  assert.equal(w.key(press('a'), s, 'a'), true);
  assert.equal(w.key(press('b'), s, 'b'), true);
  assert.deepEqual(w.diff(s, false), [], 'nothing echoed yet');
  s.echo('a');
  assert.deepEqual(w.diff(s, false), ['a']);
  s.echo('b');
  assert.deepEqual(w.diff(s, false), ['b']);
  assert.equal(w.pending, 0);
});

test('an unnumbered key that types elsewhere or nothing ends the watch', () => {
  const { w, s } = setup();
  w.key(press('a'), s, 'a');
  // Shift types nothing and keeps it.
  assert.equal(w.key(press('Shift'), s, 'shift'), false);
  assert.equal(w.pending, 1);
  for (const k of [press('Enter'), press('u', { ctrl: true }), press(' '), press('Backspace'), press('ab')]) {
    w.key(press('a'), s, 'a');
    assert.equal(w.key(k, s, 'k'), false, k.key);
    assert.equal(w.pending, 0, k.key);
  }
});

test('a key in the middle of a line, or at its last column, is not watched', () => {
  const { w, s } = setup();
  s.echo('xyz');
  s.cursor.x = 3;
  assert.equal(w.key(press('a'), s, 'a'), false, 'text after the cursor');
  s.cursor.x = s.cols - 1;
  s.cells[0]!.fill('', 2);
  assert.equal(w.key(press('a'), s, 'a'), false, 'the last column');
});

test('a disruption drops what is watched, after taking what it echoed', () => {
  const { w, s } = setup();
  w.key(press('a'), s, 'a');
  w.key(press('b'), s, 'b');
  s.echo('a');
  assert.deepEqual(w.diff(s, true), ['a']);
  s.echo('b');
  assert.deepEqual(w.diff(s, false), [], 'dropped by the disruption');
});

test('a program that echoes nothing leaves at most a bounded number watched', () => {
  const { w, s } = setup();
  s.cols = 200;
  s.cells = s.cells.map(() => Array<string>(200).fill(''));
  for (let i = 0; i < ECHO_WATCH_MAX; i++) assert.equal(w.key(press('a'), s, `${i}`), true);
  assert.equal(w.key(press('a'), s, 'over'), false);
  assert.equal(w.pending, 0);
});
