// The elements' shadow roots' styles, minified in the app's build (shadow-css.ts).

import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';

import { minifyCss, rootProperties, shadowStylesMinified, withoutFallbacks, withStylesMinified, withStylesTogether } from './shadow-css.ts';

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

test("a fallback goes where its property is always defined, and stays everywhere else", () => {
  const defined = new Set(['--salsa-space-4', '--salsa-color-border-subtle', '--salsa-color-text']);
  const css = [
    '.a { margin: 0 0 var(--salsa-space-4, 1rem); gap: var(--salsa-space-2, 0.5rem) var( --salsa-space-4 , calc(2 * 0.5rem)); }',
    ':host { --_line: var(--salsa-color-border-subtle, var(--salsa-color-border, #e2e2e6)); --_sunken: var(--salsa-color-sunken, var(--salsa-color-text, #000)); }',
    '.b { color: var(--salsa-color-text); width: calc(100% - var(--_w, 1px)); }',
  ].join('\n');
  assert.equal(
    withoutFallbacks(css, defined),
    [
      '.a { margin: 0 0 var(--salsa-space-4); gap: var(--salsa-space-2, 0.5rem) var(--salsa-space-4); }',
      ':host { --_line: var(--salsa-color-border-subtle); --_sunken: var(--salsa-color-sunken, var(--salsa-color-text)); }',
      '.b { color: var(--salsa-color-text); width: calc(100% - var(--_w, 1px)); }',
    ].join('\n'),
  );
  assert.equal(withoutFallbacks(css, new Set()), css);
  // In a module's style: before it is minified, and only when the properties are given.
  const code = 'sheet.replaceSync(`.a { margin: var(--salsa-space-4, 1rem) var(--salsa-space-1, 0.25rem); }`);';
  assert.equal(withStylesMinified(code, 'x.ts', defined).code, 'sheet.replaceSync(`.a{margin:var(--salsa-space-4) var(--salsa-space-1,.25rem)}`);');
  assert.equal(withStylesMinified(code, 'x.ts').code, 'sheet.replaceSync(`.a{margin:var(--salsa-space-4,1rem) var(--salsa-space-1,.25rem)}`);');
});

test("the properties a page always has are those of its :root rules, in every theme", () => {
  const css = [
    '/* :root { --not-this: 1; } */',
    ':root { --salsa-space-1: 0.25rem; --salsa-radius: 0.375rem; }',
    ':root,\n[data-theme="light"] { color-scheme: light; --salsa-color-bg: #f7f7f8; }',
    '[data-theme="dark"] { --salsa-color-bg: #111113; --salsa-only-dark: 1; }',
    '.x:root { --salsa-nor-this: 1; }',
  ].join('\n');
  assert.deepEqual([...rootProperties(css)].sort(), ['--salsa-color-bg', '--salsa-radius', '--salsa-space-1']);
  // The app's own tokens: every property the agent's and the lists' styles fall back from is one.
  const web = path.join(import.meta.dirname, '..');
  const tokens = rootProperties(readFileSync(path.join(web, 'app', 'src', 'ds', 'tokens.css'), 'utf8'));
  for (const name of ['ui.ts', 'agent.ts', 'targets.ts', 'recordings.ts']) {
    const source = readFileSync(path.join(web, 'packages', 'elements', 'src', name), 'utf8');
    const read = new Set([...source.matchAll(/var\((--salsa-[a-z0-9-]+)\s*,/g)].map((m) => m[1]!));
    assert.ok(read.size > 0, name);
    for (const property of read) assert.ok(tokens.has(property), `${name} falls back from ${property}, which tokens.css doesn't give :root`);
  }
});

test("the plugin takes the fallbacks from the modules it is given alone", () => {
  type Hooks = { buildStart(): void; transform(code: string, id: string): { code: string } | null };
  const plugin = shadowStylesMinified({ defined: new Set(['--salsa-space-4']), only: ['ui.ts'] }) as unknown as Hooks;
  const code = 'sheet.replaceSync(`.a { margin: var(--salsa-space-4, 1rem); }`);';
  plugin.buildStart();
  assert.equal(plugin.transform(code, '/repo/web/packages/elements/src/ui.ts')?.code, 'sheet.replaceSync(`.a{margin:var(--salsa-space-4)}`);');
  assert.equal(plugin.transform(code, '/repo/web/packages/elements/src/index.ts')?.code, 'sheet.replaceSync(`.a{margin:var(--salsa-space-4,1rem)}`);');
});

test("a chunk's styles go side by side after its imports, each call reading its variable", () => {
  const code = 'import{a as b}from"@salsa/client";var e=1;class A{f(t){t.replaceSync(`:host{display:block}`)}}class B{f(t){t.replaceSync(`p{margin:0}`);t.replaceSync(`i{width:${e}px}`)}}export{A,B};';
  const out = withStylesTogether(code, 'x.js');
  assert.equal(out.styles, 2);
  assert.equal(
    out.code,
    'import{a as b}from"@salsa/client";var _0=`:host{display:block}`,_1=`p{margin:0}`;var e=1;class A{f(t){t.replaceSync(_0)}}class B{f(t){t.replaceSync(_1);t.replaceSync(`i{width:${e}px}`)}}export{A,B};',
  );
  // A chunk with no import has them first; one with no style is left as it is.
  assert.equal(withStylesTogether('x.replaceSync(`a{b:c}`)', 'x.js').code, 'var _0=`a{b:c}`;x.replaceSync(_0)');
  assert.deepEqual(withStylesTogether('var a=1;', 'x.js'), { code: 'var a=1;', styles: 0 });
  // A name the chunk has already is not taken: the next prefix is.
  assert.equal(withStylesTogether('var _0=2,_17=3;x.replaceSync(`a{b:c}`)', 'x.js').code, 'var $0=`a{b:c}`;var _0=2,_17=3;x.replaceSync($0)');
  assert.throws(() => withStylesTogether('var _1,$1,_$1,$_1,__1;x.replaceSync(`a{b:c}`)', 'x.js'), /x\.js has every name/);
});
