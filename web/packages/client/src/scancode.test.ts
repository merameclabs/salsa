import assert from 'node:assert/strict';
import { test } from 'node:test';

import { SCANCODES, ScancodeTracker, scancodeOf } from './scancode.ts';
import { isScancode } from './swp/index.ts';

test('KeyboardEvent.code maps to set-1 scancodes', () => {
  const want: [string, number][] = [
    ['KeyA', 0x1e],
    ['KeyQ', 0x10],
    ['KeyZ', 0x2c],
    ['KeyM', 0x32],
    ['KeyL', 0x26],
    ['Digit1', 0x02],
    ['Digit9', 0x0a],
    ['Digit0', 0x0b],
    ['Enter', 0x1c],
    ['Backspace', 0x0e],
    ['Tab', 0x0f],
    ['Space', 0x39],
    ['Escape', 0x01],
    ['Minus', 0x0c],
    ['Backquote', 0x29],
    ['IntlBackslash', 0x56],
    ['ShiftLeft', 0x2a],
    ['ShiftRight', 0x36],
    ['ControlLeft', 0x1d],
    ['ControlRight', 0xe01d],
    ['AltLeft', 0x38],
    ['AltRight', 0xe038],
    ['MetaLeft', 0xe05b],
    ['MetaRight', 0xe05c],
    ['ContextMenu', 0xe05d],
    ['ArrowUp', 0xe048],
    ['ArrowLeft', 0xe04b],
    ['ArrowRight', 0xe04d],
    ['ArrowDown', 0xe050],
    ['Insert', 0xe052],
    ['Delete', 0xe053],
    ['Home', 0xe047],
    ['End', 0xe04f],
    ['PageUp', 0xe049],
    ['PageDown', 0xe051],
    ['NumpadEnter', 0xe01c],
    ['NumpadDivide', 0xe035],
    ['Numpad7', 0x47],
    ['PrintScreen', 0xe037],
    ['F1', 0x3b],
    ['F10', 0x44],
    ['F11', 0x57],
    ['F12', 0x58],
    ['CapsLock', 0x3a],
    ['NumLock', 0x45],
    ['ScrollLock', 0x46],
  ];
  for (const [code, scancode] of want) assert.equal(scancodeOf(code), scancode, code);
  // Every entry is one SWP's Scancode carries, and no two keys share one.
  const values = Object.values(SCANCODES);
  for (const v of values) assert.ok(isScancode(v), v.toString(16));
  assert.equal(new Set(values).size, values.length);
});

test('a code with no scancode sends nothing', () => {
  for (const code of ['Pause', 'Unidentified', 'MediaPlayPause', 'AudioVolumeUp', 'BrowserBack', '', 'toString']) {
    assert.equal(scancodeOf(code), null, code);
  }
  const t = new ScancodeTracker();
  assert.equal(t.down({ code: 'Pause' }), null);
  assert.equal(t.up({ code: 'Pause' }), null);
  // Composition sends nothing either.
  assert.equal(t.down({ code: 'KeyA', isComposing: true }), null);
  assert.equal(t.size, 0);
});

test('held scancodes are released newest first', () => {
  const t = new ScancodeTracker();
  assert.equal(t.down({ code: 'ShiftLeft' }), 0x2a);
  assert.equal(t.down({ code: 'KeyA' }), 0x1e);
  // A repeat is sent again, and keeps its place.
  assert.equal(t.down({ code: 'ShiftLeft' }), 0x2a);
  assert.equal(t.down({ code: 'ArrowLeft' }), 0xe04b);
  assert.equal(t.up({ code: 'KeyA' }), 0x1e);
  // A release of a key this view didn't press sends nothing.
  assert.equal(t.up({ code: 'KeyA' }), null);
  assert.equal(t.up({ code: 'KeyB' }), null);
  assert.deepEqual(t.releaseAll(), [0xe04b, 0x2a]);
  assert.deepEqual(t.releaseAll(), []);
  assert.equal(t.size, 0);
});

test('the tracker keeps the keysym each held key means, a release its press\'s', () => {
  const t = new ScancodeTracker();
  assert.equal(t.down({ code: 'ShiftLeft', key: 'Shift' }), 0x2a);
  assert.equal(t.meant(0x2a), 0xffe1);
  assert.equal(t.down({ code: 'KeyA', key: 'A' }), 0x1e);
  assert.equal(t.meant(0x1e), 0x41);
  // Shift released first: the A still means A as it is released.
  assert.equal(t.up({ code: 'ShiftLeft' }), 0x2a);
  assert.equal(t.meant(0x2a), 0xffe1);
  assert.equal(t.up({ code: 'KeyA' }), 0x1e);
  assert.equal(t.meant(0x1e), 0x41);
  // The next press means what its key is now.
  t.down({ code: 'KeyA', key: 'a' });
  assert.equal(t.meant(0x1e), 0x61);
  assert.equal(t.down({ code: 'Enter', key: 'Enter' }), 0x1c);
  assert.equal(t.meant(0x1c), 0xff0d);
  // A key that means no keysym (a dead key), and one pressed with no key said.
  t.down({ code: 'BracketLeft', key: 'Dead' });
  assert.equal(t.meant(0x1a), null);
  t.down({ code: 'KeyB' });
  assert.equal(t.meant(0x30), null);
  assert.equal(t.meant(0x2c), null);
});
