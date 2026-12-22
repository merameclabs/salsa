import assert from 'node:assert/strict';
import { test } from 'node:test';

import { DEFAULT_THEME, THEME_NAMES, themeValues } from './theme.ts';

/** A stand-in for the browser's parse: `#rrggbb` only. */
const hex = (value: string): number | null => (/^#[0-9a-f]{6}$/i.test(value) ? Number.parseInt(value.slice(1), 16) : null);

test("a theme's colours are taken by name, in DEFAULT_THEME's order", () => {
  assert.equal(THEME_NAMES.length, DEFAULT_THEME.length);
  const theme = { foreground: '#102030', background: '#FFEEDD', cursor: '#000001', red: '#aa0000', brightWhite: '#fefefe' };
  const values = themeValues(theme, hex);
  assert.equal(values[0], 0x102030);
  assert.equal(values[1], 0xffeedd);
  assert.equal(values[2], 0x000001);
  assert.equal(values[3 + 1], 0xaa0000);
  assert.equal(values[3 + 15], 0xfefefe);
  // The rest are the default's.
  for (const i of [3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]) assert.equal(values[i], DEFAULT_THEME[i]);
});

test("no theme, an empty one, and colours that aren't are the default's", () => {
  assert.deepEqual(themeValues(undefined, hex), [...DEFAULT_THEME]);
  assert.deepEqual(themeValues({}, hex), [...DEFAULT_THEME]);
  // Not a colour the parse reads, blank, or not a string: each the default's, the others kept.
  // Each one given and not taken is named in a warning; those left out aren't.
  const warnings: string[] = [];
  const warn = (message: string) => warnings.push(message);
  const values = themeValues({ foreground: 'nonsense', background: '  ', cursor: 7 as unknown as string, black: ' #010203 ' }, hex, warn);
  assert.deepEqual(values.slice(0, 3), DEFAULT_THEME.slice(0, 3));
  assert.equal(values[3], 0x010203);
  assert.equal(warnings.length, 3);
  assert.match(warnings[0]!, /foreground \("nonsense"\).*#d4d4d4/);
  assert.match(warnings[1]!, /background/);
  assert.match(warnings[2]!, /cursor \(7\)/);
  warnings.length = 0;
  themeValues({ red: '#aa0000' }, hex, warn);
  assert.deepEqual(warnings, []);
  // The default parse is the browser's: with no document to parse with, every colour is the default's.
  assert.equal(themeValues({ foreground: 'rgb(1 2 3)' }, undefined, warn)[0], DEFAULT_THEME[0]);
  assert.throws(() => themeValues('#102030' as never, hex), TypeError);
});
