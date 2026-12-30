// The elements' icons are what web/scripts/icons.mjs makes of the vendored files, and their licence
// is beside them (the app's set has the same test, web/app/src/ds/icons.test.ts).

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

import * as icons from './icons.ts';

test('icons.ts is what the script makes of icons/*.svg', () => {
  const script = fileURLToPath(new URL('../../../scripts/icons.mjs', import.meta.url));
  const made = execFileSync(process.execPath, [script, '--print', 'elements'], { encoding: 'utf8' });
  assert.equal(readFileSync(new URL('./icons.ts', import.meta.url), 'utf8'), made, 'run node web/scripts/icons.mjs elements');
});

test('each vendored file is an icon, and the set has its licence', () => {
  const files = readdirSync(new URL('./icons/', import.meta.url)).filter((f) => f.endsWith('.svg'));
  assert.equal(Object.keys(icons).length, files.length);
  for (const shapes of Object.values(icons)) assert.ok(shapes.length > 0);
  assert.match(readFileSync(new URL('./icons/LICENSE', import.meta.url), 'utf8'), /^ISC License/);
});

test('the elements draw every icon of the set', () => {
  // `<salsa-agent>` names each as `icons.NAME`; `<salsa-targets>` and `<salsa-recordings>`, in the
  // entry of Salsa's app, import the few they draw by name, so that its chunk carries only those.
  const read = (f: string) => readFileSync(new URL(f, import.meta.url), 'utf8');
  const drawn = new Set([...read('./agent.ts').matchAll(/\bicons\.(\w+)\b/g)].map((m) => m[1]));
  for (const file of ['./targets.ts', './recordings.ts']) {
    for (const m of read(file).matchAll(/import \{([^}]*)\} from '\.\/icons\.ts'/g)) for (const name of m[1]!.split(',')) drawn.add(name.trim());
  }
  for (const name of Object.keys(icons)) assert.ok(drawn.has(name), `no element draws ${name}: remove icons/ its file, or draw it`);
});

test('a shape becomes a path that draws the same outline, after another in the same path', async () => {
  const script = new URL('../../../scripts/icons.mjs', import.meta.url).href;
  const { asPath } = await import(script);
  // A relative moveto is absolute at a path's start: it stays so after another shape's.
  assert.equal(asPath('path', { d: 'm5.1 8-2.9-.8' }, 'x.svg'), 'M5.1 8l-2.9-.8');
  assert.equal(asPath('path', { d: 'm1,2 3 4' }, 'x.svg'), 'M1 2l3 4');
  assert.equal(asPath('path', { d: 'm1 2h3' }, 'x.svg'), 'M1 2h3');
  assert.equal(asPath('path', { d: 'M14 4.1 12 6' }, 'x.svg'), 'M14 4.1 12 6');
  assert.equal(asPath('circle', { cx: '12', cy: '12', r: '3' }, 'x.svg'), 'M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0');
  assert.equal(asPath('rect', { x: '5', y: '3', width: '5', height: '18', rx: '1' }, 'x.svg'), 'M6 3h3a1 1 0 0 1 1 1v16a1 1 0 0 1 -1 1h-3a1 1 0 0 1 -1 -1v-16a1 1 0 0 1 1 -1z');
  assert.equal(asPath('rect', { x: '2', y: '4', width: '6', height: '8' }, 'x.svg'), 'M2 4h6v8h-6z');
  assert.equal(asPath('line', { x1: '8', x2: '16', y1: '21', y2: '21' }, 'x.svg'), 'M8 21L16 21');
  assert.equal(asPath('polyline', { points: '22 12 16 12 14 15' }, 'x.svg'), 'M22 12 16 12 14 15');
  assert.throws(() => asPath('polygon', { points: '0 0 1 1' }, 'x.svg'), /x\.svg: a polygon can't be a path yet/);
});
