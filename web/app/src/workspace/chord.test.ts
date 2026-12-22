// The escape chord in the app.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { PreferencesSchema } from '@salsa/api';

import { DEFAULT_CHORD, chordLabel, chordOf, isChord } from './chord.ts';

const key = (code: string, mods: string) => ({
  code,
  ctrlKey: mods.includes('c'),
  altKey: mods.includes('a'),
  shiftKey: mods.includes('s'),
  metaKey: mods.includes('m'),
});

test('a key event makes a chord only by the grammar the server checks', () => {
  assert.equal(DEFAULT_CHORD, 'Ctrl+Alt+Shift+Enter');
  assert.equal(PreferencesSchema.properties.escape_chord.default, DEFAULT_CHORD);
  // Two or more modifiers, in order, then one key by code.
  assert.equal(chordOf(key('Enter', 'cas')), 'Ctrl+Alt+Shift+Enter');
  assert.equal(chordOf(key('KeyK', 'cas')), 'Ctrl+Alt+Shift+KeyK');
  assert.equal(chordOf(key('Digit1', 'cs')), 'Ctrl+Shift+Digit1');
  assert.equal(chordOf(key('F12', 'am')), 'Alt+Meta+F12');
  assert.equal(chordOf(key('Slash', 'sm')), 'Shift+Meta+Slash');
  assert.equal(chordOf(key('ArrowUp', 'casm')), 'Ctrl+Alt+Shift+Meta+ArrowUp');
  // Not a chord: one modifier or none, Tab, Escape, a modifier as the key, a code outside the list.
  for (const [code, mods] of [
    ['KeyK', 'c'],
    ['KeyK', ''],
    ['Enter', 's'],
    ['Tab', 'cas'],
    ['Escape', 'cas'],
    ['ShiftLeft', 'cas'],
    ['ControlLeft', 'ca'],
    ['MetaLeft', 'cs'],
    ['AltRight', 'cm'],
    ['F13', 'ca'],
    ['Numpad1', 'ca'],
    ['IntlBackslash', 'ca'],
    ['', 'ca'],
  ] as const) {
    assert.equal(chordOf(key(code, mods)), null, `${mods} ${code}`);
  }
  // A corpus, judged by the schema's own pattern and by the grammar's statement.
  const accept = [
    'Ctrl+Alt+Enter', 'Ctrl+Shift+KeyA', 'Ctrl+Meta+KeyZ', 'Alt+Shift+Digit0', 'Alt+Meta+Space', 'Shift+Meta+Backspace',
    'Ctrl+Alt+Shift+Meta+Delete', 'Ctrl+Alt+Meta+F1', 'Ctrl+Shift+Meta+F10', 'Alt+Shift+Meta+Home', 'Ctrl+Alt+End',
    'Ctrl+Alt+PageUp', 'Ctrl+Alt+PageDown', 'Ctrl+Alt+Insert', 'Ctrl+Alt+ArrowLeft', 'Ctrl+Alt+Backquote', 'Ctrl+Alt+Minus',
    'Ctrl+Alt+Equal', 'Ctrl+Alt+BracketLeft', 'Ctrl+Alt+BracketRight', 'Ctrl+Alt+Backslash', 'Ctrl+Alt+Semicolon',
    'Ctrl+Alt+Quote', 'Ctrl+Alt+Comma', 'Ctrl+Alt+Period', 'Ctrl+Alt+Slash',
  ];
  const refuse = [
    '', 'Enter', 'Ctrl+Enter', 'Alt+KeyK', 'Shift+Meta', 'Ctrl+Alt', 'Alt+Ctrl+Enter', 'Shift+Ctrl+KeyA', 'Meta+Ctrl+KeyA',
    'Ctrl+Ctrl+KeyA', 'Ctrl+Alt+Tab', 'Ctrl+Alt+Escape', 'Ctrl+Alt+F0', 'Ctrl+Alt+F13', 'Ctrl+Alt+Keya', 'Ctrl+Alt+KeyAB',
    'Ctrl+Alt+Digit10', 'ctrl+alt+Enter', 'Ctrl+Alt+Enter ', ' Ctrl+Alt+Enter', 'Ctrl+Alt+Shift+', 'Ctrl+Alt+K',
    'Ctrl+Alt+Shift+Enter\n', 'Control+Alt+Enter', 'Ctrl+Alt+Numpad1', 'Ctrl+Alt+Enter+Enter',
  ];
  const pattern = new RegExp(PreferencesSchema.properties.escape_chord.pattern);
  for (const chord of accept) {
    assert.equal(isChord(chord), true, chord);
    assert.equal(pattern.test(chord), true, chord);
  }
  for (const chord of refuse) {
    assert.equal(isChord(chord), false, JSON.stringify(chord));
    assert.equal(pattern.test(chord), false, JSON.stringify(chord));
  }
});

test("a chord's label names its keys as a person reads them", () => {
  assert.equal(chordLabel('Ctrl+Alt+Shift+Enter'), 'Ctrl+Alt+Shift+Enter');
  assert.equal(chordLabel('Ctrl+Alt+Shift+KeyK'), 'Ctrl+Alt+Shift+K');
  assert.equal(chordLabel('Ctrl+Shift+Digit1'), 'Ctrl+Shift+1');
  assert.equal(chordLabel('Alt+Meta+F5'), 'Alt+Meta+F5');
  assert.equal(chordLabel('Ctrl+Alt+ArrowUp'), 'Ctrl+Alt+ArrowUp');
  const punctuation = [
    ['Backquote', '`'], ['Minus', '-'], ['Equal', '='], ['BracketLeft', '['], ['BracketRight', ']'], ['Backslash', '\\'],
    ['Semicolon', ';'], ['Quote', "'"], ['Comma', ','], ['Period', '.'], ['Slash', '/'],
  ] as const;
  for (const [code, char] of punctuation) assert.equal(chordLabel(`Ctrl+Shift+${code}`), `Ctrl+Shift+${char}`);
});
