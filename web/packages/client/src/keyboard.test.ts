import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  CMD_CTRL_KEY,
  LAYOUT_KEY,
  LockSync,
  type ModifierStateLike,
  keyboardMode,
  loadSettings,
  lockStates,
  saveSetting,
} from './keyboard.ts';

test('the mode follows the query, then the setting, then the detected layout', () => {
  // The table of modes, row by row.
  const physical = (layout: string | null) => ({ mode: 'physical', layout });
  const translated = { mode: 'translated', layout: null };
  // ?keyboard=physical: the setting's layout, else the detected one, else none.
  assert.deepEqual(keyboardMode('physical', 'fr', 'de'), physical('fr'));
  assert.deepEqual(keyboardMode('physical', 'auto', 'de'), physical('de'));
  assert.deepEqual(keyboardMode('physical', 'translated', 'de'), physical('de'));
  assert.deepEqual(keyboardMode('physical', 'auto', null), physical(null));
  assert.deepEqual(keyboardMode('physical', 'translated', null), physical(null));
  // ?keyboard=translated: always, with no layout.
  for (const setting of ['auto', 'translated', 'de'] as const) {
    for (const detected of [null, 'us'] as const) {
      assert.deepEqual(keyboardMode('translated', setting, detected), translated);
    }
  }
  // No query (or another value): a layout the user chose.
  for (const query of [null, '', 'other']) {
    assert.deepEqual(keyboardMode(query, 'jp', null), physical('jp'));
    assert.deepEqual(keyboardMode(query, 'gb', 'us'), physical('gb'));
    // Translated, whatever was detected.
    assert.deepEqual(keyboardMode(query, 'translated', 'de'), translated);
    // Automatic: the detected layout, else translated.
    assert.deepEqual(keyboardMode(query, 'auto', 'de'), physical('de'));
    assert.deepEqual(keyboardMode(query, 'auto', null), translated);
  }
});

/** An in-memory storage, and one that throws. */
function memory(): Map<string, string> & { getItem(k: string): string | null; setItem(k: string, v: string): void } {
  const m = new Map<string, string>() as Map<string, string> & {
    getItem(k: string): string | null;
    setItem(k: string, v: string): void;
  };
  m.getItem = (k) => m.get(k) ?? null;
  m.setItem = (k, v) => void m.set(k, v);
  return m;
}

test('the settings are stored, with their defaults', () => {
  const s = memory();
  assert.deepEqual(loadSettings(s, false), { layout: 'auto', cmdCtrl: false });
  assert.deepEqual(loadSettings(s, true), { layout: 'auto', cmdCtrl: true });
  saveSetting(s, LAYOUT_KEY, 'de');
  saveSetting(s, CMD_CTRL_KEY, 'off');
  assert.deepEqual(loadSettings(s, true), { layout: 'de', cmdCtrl: false });
  saveSetting(s, CMD_CTRL_KEY, 'on');
  saveSetting(s, LAYOUT_KEY, 'translated');
  assert.deepEqual(loadSettings(s, false), { layout: 'translated', cmdCtrl: true });
  // An unknown value is the default.
  saveSetting(s, LAYOUT_KEY, 'xx');
  saveSetting(s, CMD_CTRL_KEY, 'maybe');
  assert.deepEqual(loadSettings(s, false), { layout: 'auto', cmdCtrl: false });
  // A storage that throws leaves the defaults, and saving to it throws nothing.
  const broken = {
    getItem(): string | null {
      throw new Error('denied');
    },
    setItem(): void {
      throw new Error('denied');
    },
  };
  assert.deepEqual(loadSettings(broken, true), { layout: 'auto', cmdCtrl: true });
  saveSetting(broken, LAYOUT_KEY, 'de');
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
