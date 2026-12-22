import assert from 'node:assert/strict';
import { test } from 'node:test';

import { KeyTracker, keysymOf, textKeysyms } from './keysym.ts';

const ev = (key: string, code: string, isComposing = false) => ({ key, code, isComposing });

test('printable keys map to Latin-1 or Unicode keysyms', () => {
  assert.equal(keysymOf('a', 'KeyA'), 0x61);
  assert.equal(keysymOf('A', 'KeyA'), 0x41);
  assert.equal(keysymOf(' ', 'Space'), 0x20);
  assert.equal(keysymOf('~', 'Backquote'), 0x7e);
  assert.equal(keysymOf(' ', 'Space'), 0xa0);
  assert.equal(keysymOf('é', 'KeyE'), 0xe9);
  assert.equal(keysymOf('ÿ', 'KeyY'), 0xff);
  assert.equal(keysymOf('€', 'KeyE'), 0x010020ac);
  assert.equal(keysymOf('ü', 'BracketLeft'), 0xfc);
  // A code point outside the BMP is one character, two UTF-16 units.
  assert.equal(keysymOf('😀', 'KeyX'), 0x0101f600);
  // Neither range: DEL and a C1 control are Unicode keysyms too.
  assert.equal(keysymOf('\u007f', 'KeyX'), 0x0100007f);
});

test('a key whose key is a C0 control sends nothing', () => {
  // xdotool typing a character with no key in the layout comes as a key event of "\0".
  for (const key of ['\0', '\u0001', '\u001b', '\u001f']) assert.equal(keysymOf(key, 'Unidentified'), null, JSON.stringify(key));
  const t = new KeyTracker();
  assert.equal(t.down(ev('\0', 'KeyE')), null);
  assert.equal(t.size, 0);
});

test('named keys and modifiers map to X keysyms', () => {
  const named: [string, number][] = [
    ['Backspace', 0xff08],
    ['Tab', 0xff09],
    ['Enter', 0xff0d],
    ['Escape', 0xff1b],
    ['Delete', 0xffff],
    ['Home', 0xff50],
    ['ArrowLeft', 0xff51],
    ['ArrowUp', 0xff52],
    ['ArrowRight', 0xff53],
    ['ArrowDown', 0xff54],
    ['PageUp', 0xff55],
    ['PageDown', 0xff56],
    ['End', 0xff57],
    ['Insert', 0xff63],
    ['ContextMenu', 0xff67],
    ['Pause', 0xff13],
    ['ScrollLock', 0xff14],
    ['PrintScreen', 0xff61],
    ['NumLock', 0xff7f],
    ['CapsLock', 0xffe5],
    ['F1', 0xffbe],
    ['F12', 0xffc9],
    ['AltGraph', 0xfe03],
  ];
  for (const [key, keysym] of named) assert.equal(keysymOf(key, key), keysym, key);
  assert.equal(keysymOf('Shift', 'ShiftLeft'), 0xffe1);
  assert.equal(keysymOf('Shift', 'ShiftRight'), 0xffe2);
  assert.equal(keysymOf('Control', 'ControlLeft'), 0xffe3);
  assert.equal(keysymOf('Control', 'ControlRight'), 0xffe4);
  assert.equal(keysymOf('Alt', 'AltLeft'), 0xffe9);
  assert.equal(keysymOf('Alt', 'AltRight'), 0xffea);
  assert.equal(keysymOf('Meta', 'MetaLeft'), 0xffeb);
  assert.equal(keysymOf('Meta', 'MetaRight'), 0xffec);
  // An unknown named key sends nothing.
  assert.equal(keysymOf('F13', 'F13'), null);
  assert.equal(keysymOf('BrowserBack', 'BrowserBack'), null);
});

test('a release sends the keysym its press sent', () => {
  const t = new KeyTracker();
  // Shift, then A; Shift released first turns the key's `key` into `a`.
  assert.equal(t.down(ev('Shift', 'ShiftLeft')), 0xffe1);
  assert.equal(t.down(ev('A', 'KeyA')), 0x41);
  // A repeat is a press again, of the same keysym.
  assert.equal(t.down(ev('A', 'KeyA')), 0x41);
  assert.equal(t.up({ code: 'ShiftLeft' }), 0xffe1);
  assert.equal(t.up({ code: 'KeyA' }), 0x41);
  // A key this view never pressed releases nothing.
  assert.equal(t.up({ code: 'KeyB' }), null);
  // Released when the page loses focus: newest first, then none.
  t.down(ev('Control', 'ControlLeft'));
  t.down(ev('Alt', 'AltRight'));
  t.down(ev('x', 'KeyX'));
  assert.deepEqual(t.releaseAll(), [0x78, 0xffea, 0xffe3]);
  assert.deepEqual(t.releaseAll(), []);
  assert.equal(t.size, 0);
});

test("a release of everything names each key's code, for its scancode", () => {
  const t = new KeyTracker();
  t.down(ev('q', 'KeyQ'));
  t.down(ev('ArrowLeft', 'ArrowLeft'));
  assert.deepEqual(t.releaseAllKeys(), [
    [0xff51, 'ArrowLeft'],
    [0x71, 'KeyQ'],
  ]);
  assert.deepEqual(t.releaseAllKeys(), []);
});

test('dead keys and composition send nothing', () => {
  const t = new KeyTracker();
  assert.equal(t.down(ev('Dead', 'Quote')), null);
  assert.equal(t.down(ev('Unidentified', 'KeyQ')), null);
  assert.equal(t.down(ev('Process', 'KeyK')), null);
  assert.equal(t.down(ev('a', 'KeyA', true)), null);
  assert.equal(t.size, 0);
  assert.equal(t.up({ code: 'Quote' }), null);
});

test('text maps to keysym presses and releases by code point', () => {
  // Latin-1 as it is; everything else from 0x01000000; one keysym for a character outside the BMP.
  assert.deepEqual(textKeysyms('aé€日😀'), [0x61, 0xe9, 0x010020ac, 0x010065e5, 0x0101f600]);
  // A line feed is Return and a tab is Tab; other C0 controls and DEL are skipped.
  assert.deepEqual(textKeysyms('a\nb\tc'), [0x61, 0xff0d, 0x62, 0xff09, 0x63]);
  assert.deepEqual(textKeysyms('\u0000\u0001\u0008\r\u001b\u007fz'), [0x7a]);
  // A C1 control and a no-break space are characters: the first a Unicode keysym.
  assert.deepEqual(textKeysyms('\u0085 '), [0x01000085, 0xa0]);
  // By code point, never by UTF-16 unit: a lone surrogate is no keysym.
  assert.deepEqual(textKeysyms('\ud83dx\ude00'), [0x78]);
  assert.deepEqual(textKeysyms(''), []);
  // Each is pressed, then released, in order.
  const sent: [number, boolean][] = [];
  for (const keysym of textKeysyms('é😀')) sent.push([keysym, true], [keysym, false]);
  assert.deepEqual(sent, [
    [0xe9, true],
    [0xe9, false],
    [0x0101f600, true],
    [0x0101f600, false],
  ]);
});
