import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Composer, type KeyLike } from './compose.ts';
import { DEFAULT_CHORD, DEFAULT_ESCAPE_CHORD, matchesChord, parseEscapeChord } from './escape.ts';

/** A key event; `mods` holds the letters of the modifiers held: c, a, s, m. */
function ev(code: string, mods: string): KeyLike {
  return {
    key: code,
    code,
    isComposing: false,
    ctrlKey: mods.includes('c'),
    altKey: mods.includes('a'),
    shiftKey: mods.includes('s'),
    metaKey: mods.includes('m'),
  };
}

test('an escape chord matches its modifiers exactly and its key by code, and a bad one is a RangeError', () => {
  assert.equal(DEFAULT_ESCAPE_CHORD, 'Ctrl+Alt+Shift+Enter');
  assert.deepEqual(DEFAULT_CHORD, { ctrl: true, alt: true, shift: true, meta: false, code: 'Enter' });
  // The default: Enter by code, with exactly Ctrl, Alt and Shift.
  assert.ok(matchesChord(DEFAULT_CHORD, ev('Enter', 'cas')));
  for (const [code, mods] of [['NumpadEnter', 'cas'], ['Enter', 'ca'], ['Enter', 'cs'], ['Enter', 'as'], ['Enter', 'casm'], ['Escape', 'cas']]) {
    assert.ok(!matchesChord(DEFAULT_CHORD, ev(code!, mods!)), `${mods}+${code}`);
  }
  // A person's own chord: its key by code (a layout's character doesn't count), its modifiers exactly.
  const k = parseEscapeChord('Ctrl+Alt+Shift+KeyK');
  assert.ok(matchesChord(k, ev('KeyK', 'cas')));
  assert.ok(!matchesChord(k, { ...ev('KeyJ', 'cas'), key: 'k' } as KeyLike));
  assert.ok(!matchesChord(k, ev('KeyK', 'casm')));
  assert.ok(!matchesChord(k, ev('Enter', 'cas')));
  const meta = parseEscapeChord('Shift+Meta+F12');
  assert.ok(matchesChord(meta, ev('F12', 'sm')));
  assert.ok(!matchesChord(meta, ev('F12', 'csm')));
  // The grammar's edges, as the server's.
  for (const good of ['Ctrl+Alt+KeyQ', 'Ctrl+Alt+Shift+Meta+Slash', 'Alt+Shift+Digit0', 'Ctrl+Meta+ArrowUp',
    'Alt+Meta+Backquote', 'Ctrl+Shift+Space', 'Ctrl+Alt+F10', 'Alt+Shift+Meta+PageDown']) {
    assert.doesNotThrow(() => parseEscapeChord(good), good);
  }
  for (const bad of ['Ctrl+KeyQ', 'Alt+Ctrl+KeyQ', 'Ctrl+Alt+Tab', 'Ctrl+Alt+Escape', 'Ctrl+Alt+keyq', 'Ctrl+Alt+Q',
    'Ctrl+Alt+F13', 'Ctrl+Alt+F0', 'Ctrl+Alt+Shift+Enter ', ' Ctrl+Alt+Shift+Enter', '', 'Ctrl+Ctrl+KeyQ',
    'Ctrl+Alt+ShiftLeft', 'ctrl+alt+KeyQ', 'Ctrl+Alt+', 'Ctrl+Alt+Shift', 'Shift+KeyQ', 'Meta+KeyQ',
    'Ctrl+Alt+Enter+KeyQ', 'Ctrl+Alt+Shift+Enter\n']) {
    assert.throws(() => parseEscapeChord(bad), (e: unknown) => e instanceof RangeError && /two or more of Ctrl/.test(e.message), JSON.stringify(bad));
  }
  assert.throws(() => parseEscapeChord(5 as unknown as string), RangeError);
  // A desktop's keys follow the chord it is given: the old chord is an ordinary key then.
  let chord = parseEscapeChord('Ctrl+Alt+Shift+KeyK');
  const escapes: string[] = [];
  const keys: string[] = [];
  const composer = new Composer(
    {
      key: (e) => {
        keys.push(e.code);
        return true;
      },
      keysym: () => {},
      clipboard: () => {},
      clipboardTooLarge: () => {},
      copyChord: () => {},
      release: () => {},
      escape: () => {
        escapes.push('escape');
      },
    },
    { setTimeout: () => 0, clearTimeout: () => {} },
    false,
    () => chord,
  );
  composer.keydown(ev('KeyK', 'cas'));
  composer.keydown(ev('Enter', 'cas'));
  assert.deepEqual([escapes, keys], [['escape'], ['Enter']]);
  chord = DEFAULT_CHORD;
  composer.keydown(ev('Enter', 'cas'));
  assert.deepEqual(escapes, ['escape', 'escape']);
});
