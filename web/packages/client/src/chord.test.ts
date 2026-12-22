import assert from 'node:assert/strict';
import { test } from 'node:test';

import { parseChord } from './chord.ts';

test('a chord is modifiers and one key, and an unknown name is a RangeError', () => {
  assert.deepEqual(parseChord('c'), { modifiers: [], key: 'c' });
  assert.deepEqual(parseChord('C'), { modifiers: [], key: 'C' });
  assert.deepEqual(parseChord('/'), { modifiers: [], key: '/' });
  assert.deepEqual(parseChord('Ctrl+C'), { modifiers: ['Ctrl'], key: 'C' });
  assert.deepEqual(parseChord('Ctrl+Alt+Delete'), { modifiers: ['Ctrl', 'Alt'], key: 'Delete' });
  assert.deepEqual(parseChord('Alt+Tab'), { modifiers: ['Alt'], key: 'Tab' });
  assert.deepEqual(parseChord('Shift+F12'), { modifiers: ['Shift'], key: 'F12' });
  assert.deepEqual(parseChord('Meta+ArrowLeft'), { modifiers: ['Meta'], key: 'ArrowLeft' });
  // `+` is a character too, and a modifier may be pressed alone.
  assert.deepEqual(parseChord('Ctrl++'), { modifiers: ['Ctrl'], key: '+' });
  assert.deepEqual(parseChord('+'), { modifiers: [], key: '+' });
  assert.deepEqual(parseChord('Meta'), { modifiers: [], key: 'Meta' });
  assert.deepEqual(parseChord('Ctrl+Shift'), { modifiers: ['Ctrl'], key: 'Shift' });
  // Names are case-sensitive; unknown names, empty chords, two keys, a repeated modifier, a
  // trailing `+` after a modifier, F13 and control characters are all refused.
  for (const bad of [
    '', 'ctrl+c', 'CTRL+C', 'Control+C', 'Ctrl+', 'Ctrl+Ctrl+c', 'Ctrl+cd', 'enter', 'Return', 'F13', 'F0',
    'Up', 'Ctrl-C', 'Ctrl+Alt+Del', '\n', '\x7f', 'Ctrl+Ctrl', 'Hyper+a', 'Ctrl+ a',
  ]) {
    assert.throws(() => parseChord(bad), RangeError, JSON.stringify(bad));
  }
});
