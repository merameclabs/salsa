// The app's build of the libraries' argument errors (argument-errors.ts).

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { transformWithOxc } from 'vite';

import { withoutArgumentMessages } from './argument-errors.ts';

test("an argument error is thrown as it was, of its type, without its message or what made it", () => {
  const code = [
    'export function zoom(z) {',
    "  if (z !== 'fit') throw new RangeError(`zoom is fit or 100%, not ${JSON.stringify(z)}`);",
    "  if (typeof z !== 'string') throw TypeError('a string');",
    '  return z;',
    '}',
  ].join('\n');
  const out = withoutArgumentMessages(code, 'zoom.js')!;
  assert.match(out, /throw new RangeError\(\);/);
  assert.match(out, /throw TypeError\(\);/);
  assert.doesNotMatch(out, /zoom is fit|a string|JSON\.stringify/);
  const zoom = new Function(`${out.replace('export ', '')}; return zoom;`)() as (z: unknown) => unknown;
  assert.throws(() => zoom('x'), (e: unknown) => e instanceof RangeError && e.message === '');
  assert.equal(zoom('fit'), 'fit');
});

test("a module of checks loses its plain errors' words too, and any other keeps them", () => {
  const code = "export function build(s) {\n  if (s.type === undefined) throw new Error(`schema-form: ${s.at} has no type`);\n  return s;\n}";
  assert.equal(withoutArgumentMessages(code, 'schema-form.js'), null);
  const out = withoutArgumentMessages(code, 'schema-form.js', new Set(['TypeError', 'RangeError', 'Error']))!;
  assert.match(out, /throw new Error\(\);/);
  assert.doesNotMatch(out, /schema-form:|has no type/);
  const build = new Function(`${out.replace('export ', '')}; return build;`)() as (s: unknown) => unknown;
  assert.throws(() => build({ at: '/x' }), (e: unknown) => e instanceof Error && e.message === '');
  assert.deepEqual(build({ type: 'string' }), { type: 'string' });
});

test('a cause stays, and a lone message goes with its trailing comma', () => {
  const out = withoutArgumentMessages("new TypeError('m', { cause: e }); new RangeError(\n  'm',\n);", 'x.js')!;
  assert.equal(out, "new TypeError('', { cause: e }); new RangeError();");
});

test('every other error keeps its words, and a module with no argument error is left alone', () => {
  const code = "throw new Error('kept'); throw new DOMException('kept too', 'InvalidStateError'); if (e instanceof TypeError) TypeError.prototype;";
  assert.equal(withoutArgumentMessages(code, 'x.js'), null);
});

test('a module that names TypeError otherwise (its own binding, perhaps) fails the build', () => {
  assert.throws(() => withoutArgumentMessages("const TypeError = Mine; throw new TypeError('m');", 'x.js'), /x\.js names TypeError otherwise/);
  assert.throws(() => withoutArgumentMessages('function f(RangeError) { return new RangeError(1); }', 'x.js'), /names RangeError otherwise/);
});

test("the libraries' sources hold argument errors with words, which the app's build leaves out", async () => {
  // Read as the build reads them: TypeScript transformed to JavaScript first.
  for (const file of ['../packages/client/src/desktop-session.ts', '../packages/elements/src/index.ts', '../packages/client/src/escape.ts']) {
    const path = new URL(file, import.meta.url).pathname;
    const { code } = await transformWithOxc(readFileSync(path, 'utf8'), path);
    assert.match(code, /(?:Type|Range)Error\([`'"]/, file);
    const out = withoutArgumentMessages(code, path);
    assert.ok(out !== null, file);
    assert.doesNotMatch(out, /(?:Type|Range)Error\([`'"]/, file);
  }
});
