import assert from 'node:assert/strict';
import { test } from 'node:test';

import { KeyFilter } from './keyfilter.ts';
import type { KeyLike } from './compose.ts';
import { LAYOUTS, LAYOUT_CODES, SKIP } from './layouts.ts';
import { US_SHIFTED, type UnshiftedKeyLike, unshifted } from './unshifted.ts';

/** A key event; `mods` holds the modifiers' letters: c, a, s, m, g for AltGr, k for Caps Lock on. */
function ev(key: string, code: string, mods = ''): UnshiftedKeyLike {
  return {
    key,
    code,
    ctrlKey: mods.includes('c'),
    altKey: mods.includes('a'),
    shiftKey: mods.includes('s'),
    metaKey: mods.includes('m'),
    capsLock: mods.includes('k'),
    altGraph: mods.includes('g'),
  };
}

test('the US Shift layer has a character for each of the layouts’ keys', () => {
  assert.equal([...US_SHIFTED].length, LAYOUT_CODES.length);
  assert.equal(US_SHIFTED[LAYOUT_CODES.indexOf('Digit4')], '$');
  assert.equal(US_SHIFTED[LAYOUT_CODES.indexOf('Minus')], '_');
  assert.equal(US_SHIFTED[LAYOUT_CODES.indexOf('KeyA')], 'A');
  assert.equal(US_SHIFTED[LAYOUT_CODES.indexOf('Slash')], '?');
  assert.equal(US_SHIFTED[LAYOUT_CODES.indexOf('IntlBackslash')], SKIP);
});

test('Playwright’s typing of a shifted character, with no Shift down, is one', () => {
  // `echo AGENT_$((6*7))`'s shifted characters, as Playwright's US keyboard sends them.
  for (const [key, code] of [
    ['A', 'KeyA'],
    ['G', 'KeyG'],
    ['_', 'Minus'],
    ['$', 'Digit4'],
    ['(', 'Digit9'],
    ['*', 'Digit8'],
    [')', 'Digit0'],
    ['>', 'Period'],
  ] as const) {
    assert.equal(unshifted(ev(key, code)), true, key);
  }
});

test('an on-screen keyboard’s shifted character, with no code, is one', () => {
  assert.equal(unshifted(ev('!', '')), true);
  assert.equal(unshifted(ev('Q', '')), true);
  // Its unshifted characters aren't.
  assert.equal(unshifted(ev('q', '')), false);
  assert.equal(unshifted(ev('1', '')), false);
});

test('a real keyboard’s keys are not', () => {
  // Shift held, as a person's.
  assert.equal(unshifted(ev('$', 'Digit4', 's')), false);
  assert.equal(unshifted(ev('A', 'KeyA', 's')), false);
  // Unshifted characters.
  for (const [key, code] of [
    ['a', 'KeyA'],
    ['4', 'Digit4'],
    [' ', 'Space'],
    ['-', 'Minus'],
  ] as const) {
    assert.equal(unshifted(ev(key, code)), false, key);
  }
  // Another key's character: an AZERTY keyboard's `a` on KeyQ, `&` on Digit1, `*` on Backslash.
  assert.equal(unshifted(ev('a', 'KeyQ')), false);
  assert.equal(unshifted(ev('&', 'Digit1')), false);
  assert.equal(unshifted(ev('*', 'Backslash')), false);
  // The numpad's `*` and `+`.
  assert.equal(unshifted(ev('*', 'NumpadMultiply')), false);
  assert.equal(unshifted(ev('+', 'NumpadAdd')), false);
  // A capital with Caps Lock on.
  assert.equal(unshifted(ev('A', 'KeyA', 'k')), false);
  // With Caps Lock on, a shifted symbol still is one.
  assert.equal(unshifted(ev('$', 'Digit4', 'k')), true);
  // A chord, a named key, a dead key.
  assert.equal(unshifted(ev('A', 'KeyA', 'c')), false);
  assert.equal(unshifted(ev('@', 'Digit2', 'a')), false);
  assert.equal(unshifted(ev('A', 'KeyA', 'm')), false);
  assert.equal(unshifted(ev('Enter', 'Enter')), false);
  assert.equal(unshifted(ev('Dead', 'Quote')), false);
});

test('no layout types a US Shift character on its key with no modifier', () => {
  // So a real keyboard's unshifted key, of any layout Salsa knows, is never one.
  for (const layout of LAYOUTS) {
    const chars = [...layout.base];
    LAYOUT_CODES.forEach((code, i) => {
      const key = chars[i]!;
      if (key === SKIP) return;
      assert.equal(unshifted(ev(key, code)), false, `${layout.id} ${code} ${key}`);
    });
  }
});

test('a character of AltGr’s layer is a real keyboard’s', () => {
  // Linux reports AltGr with no Alt: Swedish AltGr+2 and +4, Spanish AltGr+3, French AltGr+3.
  for (const [key, code] of [
    ['@', 'Digit2'],
    ['$', 'Digit4'],
    ['#', 'Digit3'],
  ] as const) {
    assert.equal(unshifted(ev(key, code, 'g')), false, key);
    assert.equal(unshifted(ev(key, code)), true, key);
  }
});

test('the key filter carries Caps Lock’s and AltGr’s states from a DOM event’s getModifierState', () => {
  const out: KeyLike[] = [];
  const filter = new KeyFilter(
    {
      keydown: (e) => (out.push(e), true),
      keyup: () => true,
    },
    { setTimeout: () => 0, clearTimeout: () => {} },
    { windows: false, apple: false, cmdCtrl: () => false },
  );
  const dom = {
    key: 'A',
    code: 'KeyA',
    isComposing: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    metaKey: false,
    timeStamp: 0,
    getModifierState: (k: string) => k === 'CapsLock',
  };
  filter.keydown(dom);
  assert.equal(out[0]?.capsLock, true);
  assert.equal(out[0]?.altGraph, false);
  assert.equal(unshifted(out[0]!), false);
  // AltGr held on Linux: a Swedish AltGr+4, with no Alt.
  const altGr = { ...dom, key: '$', code: 'Digit4', timeStamp: 1, getModifierState: (k: string) => k === 'AltGraph' };
  filter.keydown(altGr);
  assert.equal(out[1]?.altGraph, true);
  assert.equal(unshifted(out[1]!), false);
});
