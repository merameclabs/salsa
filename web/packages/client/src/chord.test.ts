import assert from 'node:assert/strict';
import { test } from 'node:test';

import { desktopKeys, parseChord } from './chord.ts';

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

test("a desktop's letter under Shift is its capital, and nothing else changes", () => {
  const last = (chord: string) => desktopKeys(parseChord(chord)).at(-1);
  assert.deepEqual(last('Ctrl+Shift+s'), [0x53, 0x1f]);
  assert.deepEqual(last('Ctrl+Shift+S'), [0x53, 0x1f]);
  assert.deepEqual(last('Shift+é'), [0xc9, 0]);
  assert.deepEqual(last('Ctrl+s'), [0x73, 0x1f]);
  // A digit's shifted character is the host's layout's to say, ß has no single capital, and a
  // named key is no letter.
  assert.deepEqual(last('Ctrl+Shift+1'), [0x31, 0x02]);
  assert.deepEqual(last('Shift+ß'), [0xdf, 0]);
  assert.deepEqual(last('Shift+Tab'), [0xff09, 0x0f]);
  assert.deepEqual(last('Ctrl+Shift'), [0xffe1, 0x2a]);
});

test("a desktop's character that needs Shift has it, and one with no US key has no scancode", () => {
  const keys = (chord: string) => desktopKeys(parseChord(chord));
  assert.deepEqual(keys(':'), [[0xffe1, 0x2a], [0x3a, 0]]);
  assert.deepEqual(keys('A'), [[0xffe1, 0x2a], [0x41, 0x1e]]);
  assert.deepEqual(keys('/'), [[0x2f, 0x35]]);
  assert.deepEqual(keys('é'), [[0xe9, 0]]);
  // Under a modifier a chord is what it says.
  assert.deepEqual(keys('Ctrl+C'), [[0xffe3, 0x1d], [0x43, 0x2e]]);
});
