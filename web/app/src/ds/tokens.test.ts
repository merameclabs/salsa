// The tokens' contrast (WCAG 2.2 AA), in both themes, as tokens.css's header
// says: text 4.5:1 on the page, the raised and the sunken surface and on its own subtle background;
// a text-on colour 4.5:1 on its fill; the focus ring and the controls' border 3:1. axe measures
// what a page happens to show; this holds every pair, so that a value changed later (the look is
// a maintainer's to adjust) can't quietly break one.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const CSS = readFileSync(new URL('./tokens.css', import.meta.url), 'utf8');
const SURFACES = ['bg', 'surface', 'sunken'];
const STATUSES = ['success', 'warning', 'danger', 'info'];

/** A theme's colours, by their names after `--salsa-color-`. */
function colours(theme: string): Map<string, string> {
  const block = new RegExp(`\\[data-theme="${theme}"\\] \\{([^}]*)\\}`).exec(CSS);
  assert.ok(block?.[1] !== undefined, `tokens.css has no ${theme} theme`);
  return new Map([...block[1].matchAll(/--salsa-color-([a-z-]+): (#[0-9a-f]{6});/g)].map(([, name = '', value = '']) => [name, value]));
}

/** WCAG's relative luminance of `#rrggbb`. */
function luminance(hex: string): number {
  const [r = 0, g = 0, b = 0] = [1, 3, 5].map((i) => {
    const c = Number.parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function ratio(a: string, b: string): number {
  const [light = 0, dark = 0] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (light + 0.05) / (dark + 0.05);
}

for (const theme of ['light', 'dark']) {
  test(`the ${theme} theme's colours meet WCAG AA on what they are drawn on`, () => {
    const all = colours(theme);
    const meets = (fore: string, back: string, least: number) => {
      const [f, b] = [all.get(fore), all.get(back)];
      assert.ok(f !== undefined && b !== undefined, `${theme}: --salsa-color-${f === undefined ? fore : back} is not a colour of tokens.css`);
      const got = ratio(f, b);
      assert.ok(got >= least, `${theme}: ${fore} on ${back} is ${got.toFixed(2)}:1, under ${least}:1`);
    };
    for (const surface of SURFACES) {
      // Text, and what is drawn as text: a link (the accent), a status's or an error's words.
      for (const text of ['text', 'text-muted', 'accent', ...STATUSES]) meets(text, surface, 4.5);
      // A control's boundary and the focus ring.
      for (const line of ['border', 'focus']) meets(line, surface, 3);
    }
    for (const fill of ['accent', ...STATUSES]) {
      meets(`${fill}-text`, fill, 4.5);
      // A pill's word, or the current place's, on its tint; and plain text on one (an error's box).
      meets(fill, `${fill}-subtle`, 4.5);
      meets('text', `${fill}-subtle`, 4.5);
    }
  });
}
