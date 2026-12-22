// The elements' own values: what an element draws with when the host sets no
// token is Salsa's light theme, and the embedder's guide says the same value. checks/embed/theme.py
// holds the names together; this holds the values, in the three places a changed one has to
// change: the app's tokens (web/app/src/ds/tokens.css), the elements' fallbacks (`var(--salsa-NAME,
// VALUE)` in this directory) and the guide's table (docs/guides/embedding.md, "Theming").

import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';

const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8');

/** The app's tokens in the light theme: all that tokens.css sets before its dark theme. */
const css = read('../../../app/src/ds/tokens.css');
const TOKENS = new Map([...css.slice(0, css.indexOf('[data-theme="dark"]')).matchAll(/(--salsa-[a-z0-9-]+):\s*([^;]+);/g)].map(([, name = '', value = '']) => [name, value.trim()]));
/** The guide's table: each property and the value it gives as Salsa's. */
const GUIDE = new Map([...read('../../../../docs/guides/embedding.md').matchAll(/^\|\s*`(--salsa-[a-z0-9-]+)`\s*\|[^|]*\|\s*`([^`]*)`/gm)].map(([, name = '', value = '']) => [name, value]));
/** The elements keep a shorter list of mono fonts than the app's, and the guide says theirs. */
const OWN = new Set(['--salsa-font-family-mono']);

/** Each `var(--salsa-NAME, VALUE)` of the elements' styles, as [NAME, VALUE, file]. A fallback that
 * is another token (`var(--salsa-color-sunken, var(--salsa-color-bg, #f0f0f2))`: the older token a
 * host may have set) is passed through: the value at its end is the first name's. */
function fallbacks(): [string, string, string][] {
  const found: [string, string, string][] = [];
  for (const file of readdirSync(new URL('./', import.meta.url)).filter((f) => f.endsWith('.ts') && !f.endsWith('.test.ts'))) {
    for (const [, name = '', older, value = ''] of read(`./${file}`).matchAll(/var\((--salsa-[a-z0-9-]+),\s*(?:var\((--salsa-[a-z0-9-]+),\s*)?([^()]+?)\)/g)) {
      found.push([name, value.trim(), file]);
      if (older !== undefined) assert.ok(GUIDE.has(older), `${file}: ${name} falls back to ${older}, which the guide doesn't list`);
    }
  }
  return found;
}

test("an element's value for an unset token is the light theme's, and the guide's", () => {
  const all = fallbacks();
  assert.ok(all.length > 50, 'the elements read their tokens as var(--salsa-NAME, VALUE)');
  for (const [name, value, file] of all) {
    assert.equal(value, GUIDE.get(name), `${file}: ${name}'s value, and the guide's (docs/guides/embedding.md, "Theming")`);
    if (TOKENS.has(name) && !OWN.has(name)) assert.equal(value, TOKENS.get(name), `${file}: ${name}'s value, and web/app/src/ds/tokens.css's`);
  }
});

test("the guide's value for each of the app's tokens is the light theme's", () => {
  for (const [name, value] of GUIDE) {
    if (TOKENS.has(name) && !OWN.has(name)) assert.equal(value, TOKENS.get(name), `${name} in docs/guides/embedding.md, and in web/app/src/ds/tokens.css`);
  }
});
