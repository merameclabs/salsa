// The import of Preact's `h` that the app's build adds to each .tsx module (preact-h.ts).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { transformSync } from 'rolldown/utils';

import { PRAGMA, PRAGMA_FRAG, withPreactH } from './preact-h.ts';

test('the import goes at the end, so every line and column before it stays where it was', () => {
  const source = "import { useState } from 'preact/hooks';\nexport const A = () => <p>{useState(1)[0]}</p>;\n";
  const out = withPreactH('a.tsx', source);
  assert.ok(out.startsWith(source));
  assert.match(out.slice(source.length), /^\nimport \{ h as __h, Fragment as __F \} from 'preact';\n$/);
});

test('a module that names __h or __F fails, and a longer name with them in it does not', () => {
  assert.throws(() => withPreactH('b.tsx', 'const __h = 1;'), /b\.tsx names __h, the name the app's build gives Preact's h/);
  assert.throws(() => withPreactH('c.tsx', 'f(__F);'), /c\.tsx names __F, the name the app's build gives Preact's Fragment/);
  assert.doesNotThrow(() => withPreactH('d.tsx', 'const __hx = 1, a__F = 2, x__h = 3;'));
});

test("the classic transform's elements are Preact's h calls with the imported names", () => {
  const code = withPreactH('e.tsx', 'export const E = ({ n }: { n: number }) => <><ul class="x">{[1, 2].map((i) => <li key={i}>{i + n}</li>)}</ul><br /></>;\n');
  const out = transformSync('e.tsx', code, { jsx: { runtime: 'classic', pragma: PRAGMA, pragmaFrag: PRAGMA_FRAG } });
  assert.deepEqual(out.errors, []);
  const js = out.code.replaceAll('/* @__PURE__ */ ', '');
  assert.match(js, /__h\(__F, null, __h\("ul", \{ class: "x" \}/);
  assert.match(js, /__h\("li", \{ key: i \}, i \+ n\)/);
  assert.doesNotMatch(js, /children|jsx-runtime/);
  assert.match(js, /import \{ h as __h, Fragment as __F \} from "preact";\n$/);
});
