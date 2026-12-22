// The elements' shadow roots' styles, minified in the app's build (shadow-css.ts).

import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';

import { minifyCss, shadowStylesMinified, withStylesMinified } from './shadow-css.ts';

test('a style handed to replaceSync is minified, and one with ${…} or a backslash is left as it is', () => {
  const code = `sheet.replaceSync(\`
:host { display: block; }
/* A comment. */
.box  { color: var(--salsa-color, #ffffff); }
\`);
other.replaceSync(\`.a { width: \${w}px; }\`);
third.replaceSync(\`.b::before { content: "\\\\2022"; }\`);`;
  const out = withStylesMinified(code, 'x.ts');
  assert.equal(out.styles, 1);
  assert.ok(out.code.startsWith('sheet.replaceSync(`:host{display:block}.box{color:var(--salsa-color,#fff)}`);'), out.code);
  assert.ok(out.code.includes('other.replaceSync(`.a { width: ${w}px; }`);'));
  assert.ok(out.code.includes('third.replaceSync(`.b::before { content: "\\\\2022"; }`);'));
  assert.throws(() => minifyCss('.a { color: red; } }', 'x.ts'), /x\.ts: a shadow root's style isn't CSS/);
  // A control character comes out of lightningcss escaped (`\\1 `), which the template literal would
  // read as its own escape: that style is left as it is written too.
  const control = 'four.replaceSync(`.c::before { content: "\u0001"; }`);';
  assert.deepEqual(withStylesMinified(control, 'x.ts'), { code: control, styles: 0 });
});

test("every style of @salsa/elements is minified, to CSS with the same rules", () => {
  const dir = path.join(import.meta.dirname, '..', 'packages', 'elements', 'src');
  let styles = 0;
  for (const name of readdirSync(dir).filter((n) => n.endsWith('.ts') && !n.endsWith('.test.ts'))) {
    const code = readFileSync(path.join(dir, name), 'utf8');
    const out = withStylesMinified(code, name);
    styles += out.styles;
    // Minifying again changes nothing: the first pass kept what lightningcss reads.
    assert.equal(withStylesMinified(out.code, name).code, out.code, name);
  }
  // ui.ts, index.ts, agent.ts, targets.ts and recordings.ts.
  assert.equal(styles, 5);
});

test("the plugin writes the elements' sources alone, and fails a build that minified no style", () => {
  type Hooks = {
    buildStart(): void;
    transform(code: string, id: string): { code: string } | null;
    generateBundle(this: { error(message: string): never }): void;
  };
  const plugin = shadowStylesMinified() as unknown as Hooks;
  const build = { error: (message: string): never => { throw new Error(message); } };
  const code = 's.replaceSync(`.a { color: red; }`);';
  plugin.buildStart();
  assert.equal(plugin.transform(code, '/repo/web/app/src/x.ts'), null);
  assert.equal(plugin.transform('const a = 1;', '/repo/web/packages/elements/src/lists.ts'), null);
  assert.throws(() => plugin.generateBundle.call(build), /minified no shadow root's style/);
  assert.deepEqual(plugin.transform(code, '/repo/web/packages/elements/src/ui.ts?v=1'), { code: 's.replaceSync(`.a{color:red}`);', map: null });
  plugin.generateBundle.call(build);
});
