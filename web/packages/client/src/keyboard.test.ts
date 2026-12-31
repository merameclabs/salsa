import assert from 'node:assert/strict';
import { test } from 'node:test';

import { LockSync, type ModifierStateLike, keyboardMode, lockStates } from './keyboard.ts';

test('the mode follows the setting, then the detected layout', () => {
  const physical = (layout: string | null) => ({ mode: 'physical', layout });
  const translated = { mode: 'translated', layout: null };
  // A layout the user chose.
  assert.deepEqual(keyboardMode('jp', null), physical('jp'));
  assert.deepEqual(keyboardMode('gb', 'us'), physical('gb'));
  // Translated, whatever was detected.
  assert.deepEqual(keyboardMode('translated', 'de'), translated);
  assert.deepEqual(keyboardMode('translated', null), translated);
  // Automatic: the detected layout, else translated.
  assert.deepEqual(keyboardMode('auto', 'de'), physical('de'));
  assert.deepEqual(keyboardMode('auto', null), translated);
});

/** An event with `code` (none for a pointer event), the locks that are on, and its type. */
function ev(code: string | undefined, on: string[] = [], type = 'keydown'): ModifierStateLike {
  const e: ModifierStateLike = { type, getModifierState: (key) => on.includes(key) };
  if (code !== undefined) e.code = code;
  return e;
}

test('the first key or pointer event after focus sends the lock states before it', () => {
  const sent: number[] = [];
  let enabled = true;
  const sync = new LockSync((locks) => sent.push(locks), () => enabled);
  // Nothing before a focus.
  sync.before(ev('KeyA'));
  assert.deepEqual(sent, []);
  // A focus, then a key: one Sync, with that key's states; the next key sends none.
  sync.focus();
  sync.before(ev('KeyA', ['CapsLock', 'NumLock']));
  sync.before(ev('KeyB', ['CapsLock']));
  assert.deepEqual(sent, [6]);
  // A focus, then a pointer event (no code).
  sync.focus();
  sync.before(ev(undefined, ['ScrollLock']));
  sync.before(ev(undefined));
  assert.deepEqual(sent, [6, 1]);
  // Two focuses with nothing between: still one.
  sync.focus();
  sync.focus();
  sync.before(ev('Enter'));
  sync.before(ev('Enter'));
  assert.deepEqual(sent, [6, 1, 0]);
  // Not enabled (a joined page, or one that doesn't control the session): none is sent, and one
  // is still due once it is.
  sync.focus();
  enabled = false;
  sync.before(ev('KeyA', ['CapsLock']));
  assert.deepEqual(sent, [6, 1, 0]);
  enabled = true;
  sync.before(ev('KeyA', ['CapsLock']));
  assert.deepEqual(sent, [6, 1, 0, 4]);
  // The bits: Scroll 1, Num 2, Caps 4; never Kana.
  assert.equal(lockStates(ev('KeyA', ['ScrollLock', 'NumLock', 'CapsLock', 'KanaMode'])), 7);
  assert.equal(lockStates(ev('KeyA')), 0);
});

test("a vnc desktop's lock states go again when they change", () => {
  const sent: number[] = [];
  let changes = true;
  const sync = new LockSync((locks) => sent.push(locks), () => true, () => changes);
  // Nothing before the focus's own.
  sync.before(ev('KeyA', ['CapsLock']));
  assert.deepEqual(sent, []);
  sync.focus();
  sync.before(ev('KeyA'));
  sync.before(ev('KeyB'));
  assert.deepEqual(sent, [0]);
  // Caps Lock turned on (Mac: a keydown alone): the next event sends the new states, once.
  sync.before(ev('CapsLock', ['CapsLock'], 'keydown'));
  sync.before(ev('CapsLock', ['CapsLock'], 'keyup'));
  sync.before(ev('KeyA', ['CapsLock']));
  sync.before(ev(undefined, ['CapsLock']));
  assert.deepEqual(sent, [0, 4]);
  // Turned off with no event of its own (Mac's keyup alone is a lock key's): the same.
  sync.before(ev('KeyA'));
  assert.deepEqual(sent, [0, 4, 0]);
  // An rdp desktop's (no `changes`): one per focus, as before.
  changes = false;
  sync.before(ev('KeyA', ['NumLock']));
  assert.deepEqual(sent, [0, 4, 0]);
  // A new focus starts again from its own.
  changes = true;
  sync.focus();
  sync.before(ev('KeyA', ['NumLock']));
  sync.before(ev('KeyA', ['NumLock']));
  assert.deepEqual(sent, [0, 4, 0, 2]);
});

test("a lock key's own events don't send the lock states", () => {
  const sent: number[] = [];
  const sync = new LockSync((locks) => sent.push(locks), () => true);
  sync.focus();
  // Caps Lock pressed and released, then Num Lock and Scroll Lock: none sends it.
  for (const code of ['CapsLock', 'NumLock', 'ScrollLock']) {
    sync.before(ev(code, ['CapsLock'], 'keydown'));
    sync.before(ev(code, ['CapsLock'], 'keyup'));
  }
  assert.deepEqual(sent, []);
  // The next other key does, with the states it reports.
  sync.before(ev('KeyA', ['CapsLock', 'NumLock']));
  assert.deepEqual(sent, [6]);
  // A lock key after that sends nothing more until the next focus.
  sync.before(ev('CapsLock'));
  sync.before(ev('CapsLock', [], 'keyup'));
  sync.before(ev('KeyA'));
  assert.deepEqual(sent, [6]);
  // Never between a lock key's press and its release: an event in between (a pointer's, another
  // key's) waits, and the first one after the release sends it.
  sync.focus();
  sync.before(ev('CapsLock', [], 'keydown'));
  sync.before(ev(undefined, ['CapsLock']));
  sync.before(ev('KeyA', ['CapsLock']));
  sync.before(ev('CapsLock', [], 'keydown'));
  assert.deepEqual(sent, [6]);
  sync.before(ev('CapsLock', ['CapsLock'], 'keyup'));
  assert.deepEqual(sent, [6]);
  sync.before(ev(undefined, ['CapsLock']));
  assert.deepEqual(sent, [6, 4]);
  // A lock key held across a focus change isn't waited for: its release may never come here.
  sync.before(ev('NumLock', [], 'keydown'));
  sync.focus();
  sync.before(ev('KeyB', ['NumLock']));
  assert.deepEqual(sent, [6, 4, 2]);
});
