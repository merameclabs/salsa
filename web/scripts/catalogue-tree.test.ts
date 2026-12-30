// The app's build of the message catalogue (catalogue-tree.ts).

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import path from 'node:path';
import { test } from 'node:test';
import { gzipSync } from 'node:zlib';

import { en } from '../app/src/messages/en.ts';
import { catalogueAsTree, catalogueModule, catalogueTree, wordsModule } from './catalogue-tree.ts';

/** What a module's code exports as `en`, run as the browser runs it. */
async function run(code: string): Promise<unknown> {
  return ((await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`)) as { en: unknown }).en;
}

test("a key's parts are the tree's, a plural is a pair, and a key that is also a prefix keeps its message under ''", () => {
  const small = {
    'app.name': 'Salsa',
    'app.title': '{page} · Salsa',
    'app.title.waiting': '({n}) {page} · Salsa',
    'home.count': { one: '{count} target', other: '{count} targets' },
    'kind.ssh': 'SSH',
    'lease.request.2fa': 'A code',
  };
  assert.deepEqual(catalogueTree(small), {
    app: { name: 'Salsa', title: { '': '{page} · Salsa', waiting: '({n}) {page} · Salsa' } },
    home: { count: ['{count} target', '{count} targets'] },
    kind: { ssh: 'SSH' },
    lease: { request: { '2fa': 'A code' } },
  });
  // The prefix after its longer key, too.
  assert.deepEqual(catalogueTree({ 'a.b.c': 'x', 'a.b': 'y' }), { a: { b: { c: 'x', '': 'y' } } });
});

test('what the tree has no way to say is refused', () => {
  assert.throws(() => catalogueTree({ 'a..b': 'x' }), /empty part/);
  assert.throws(() => catalogueTree({ 'a.b': { one: 'x' } } as never), /neither a string nor \{one, other\}/);
  assert.throws(() => catalogueTree({ 'a.b': { one: 'x', other: 'y', few: 'z' } } as never), /neither/);
});

test('the built module makes the source catalogue again, key for key, and is smaller gzipped', async () => {
  const file = path.join(import.meta.dirname, '..', 'app', 'src', 'messages', 'en.ts');
  const source = stripTypeScriptTypes(readFileSync(file, 'utf8'));
  const built = catalogueModule(en);
  const made = (await run(built)) as Record<string, unknown>;
  assert.deepEqual(made, en);
  assert.deepEqual(Object.keys(made).sort(), Object.keys(en).sort());
  assert.ok(Object.keys(en).length > 1000);
  // A key that is also a prefix (`app.title`), and a plural.
  assert.equal(made['app.title'], en['app.title']);
  assert.deepEqual(made['home.count'], en['home.count']);
  const gz = (code: string) => gzipSync(code, { level: 9 }).length;
  assert.ok(gz(built) < gz(source) - 1500, `the tree is ${gz(built)} bytes gzipped, the source ${gz(source)}`);
});

test('the plugin writes en.ts alone, from its JavaScript, and fails a build that never loaded it', async () => {
  type Hooks = {
    buildStart(): void;
    transform(code: string, id: string): Promise<{ code: string; map: null } | null>;
    generateBundle(this: { error(message: string): never }): void;
  };
  const plugin = catalogueAsTree() as unknown as Hooks;
  const build = { error: (message: string): never => { throw new Error(message); } };
  const code = "export const en = { 'a.b': 'x', 'a.c': { one: '{count} y', other: '{count} ys' } };";
  plugin.buildStart();
  assert.equal(await plugin.transform(code, '/repo/web/app/src/messages/index.ts'), null);
  assert.equal(await plugin.transform(code, '/repo/web/app/src/en.ts'), null);
  assert.throws(() => plugin.generateBundle.call(build), /loaded no app\/src\/messages\/en\.ts/);
  const out = await plugin.transform(code, '/repo/web/app/src/messages/en.ts?v=1');
  assert.ok(out !== null);
  assert.deepEqual(await run(out.code), { 'a.b': 'x', 'a.c': { one: '{count} y', other: '{count} ys' } });
  plugin.generateBundle.call(build);
  await assert.rejects(plugin.transform('export const other = {};', '/repo/web/app/src/messages/en.ts'), /exports no `en`/);
  // The next build of the same plugin starts again.
  plugin.buildStart();
  assert.throws(() => plugin.generateBundle.call(build), /loaded no/);
});

test("the numbered keys' messages are a list by their numbers, and a key of another module's number isn't carried again", async () => {
  const small = { 'a.x': 'X', 'b.y': { one: '{count} y', other: '{count} ys' }, 'd.w': 'W', 'g.t': 'X' };
  // g.t has a.x's message, and its number: the list has it once.
  const ids = new Map([['a.x', 0], ['b.y', 1], ['g.t', 0]]);
  const built = catalogueModule(small, { ids, range: [0, 2] });
  // One string, a | between two messages, a plural's two forms on two lines.
  assert.ok(built.includes(', 0, "X|{count} y\\n{count} ys")'), built);
  assert.ok(!built.includes('a.x') && !built.includes('"x"') && !built.includes('g.t'), built);
  assert.deepEqual(await run(built), { 0: 'X', 1: { one: '{count} y', other: '{count} ys' }, 'd.w': 'W' });
  // A group's words add theirs to the same object; h.s has en.ts's number 0 (its message is X), so
  // the group's module carries nothing of it.
  const here = `data:text/javascript;base64,${Buffer.from(built).toString('base64')}`;
  const words = wordsModule({ 'e.v': 'V', 'f.u': 'U', 'h.s': 'X' }, here, { ids: new Map([['e.v', 2], ['f.u', 3], ['h.s', 0]]), range: [2, 4] });
  assert.ok(words.includes(', 2, "V|U")') && !words.includes('h.s'), words);
  const both = (await import(`data:text/javascript;base64,${Buffer.from(`${words}export { en } from ${JSON.stringify(here)};`).toString('base64')}`)) as { en: unknown };
  assert.deepEqual(both.en, { 0: 'X', 1: { one: '{count} y', other: '{count} ys' }, 'd.w': 'W', 2: 'V', 3: 'U' });
  // A range whose message is missing would shift the rest: refused.
  assert.throws(() => catalogueModule({ 'a.x': 'X' }, { ids, range: [0, 2] }), /no message numbered 1/);
  // So is a message the list would read as two, or as a plural, or not at all.
  for (const bad of ['two\nlines', 'a | b', '']) {
    assert.throws(() => catalogueModule({ 'a.x': bad }, { ids: new Map([['a.x', 0]]), range: [0, 1] }), /empty, or holds a \| or a line break/);
  }
  assert.throws(() => catalogueModule({ 'a.x': { one: 'a', other: 'two\nlines' } }, { ids: new Map([['a.x', 0]]), range: [0, 1] }), /holds a \| or a line break/);
  // A range of no messages adds none.
  assert.deepEqual(await run(catalogueModule({ 'd.w': 'W' }, { ids: new Map(), range: [0, 0] })), { 'd.w': 'W' });
});

test("a message that takes its params by position names its placeholders by their places, in the list alone", async () => {
  const small = { 'a.x': 'Removed {name} from {target}.', 'b.y': { one: '{count} job of {name}', other: '{count} jobs of {name}' }, 'c.z': 'Kept {name}.', 'd.w': 'Hello {name}' };
  const ids = new Map([['a.x', 0], ['b.y', 1], ['c.z', 2]]);
  // a.x's calls give the target first; b.y is a plural, its count first; c.z keeps its names.
  const positional = new Map([[0, ['target', 'name']], [1, ['count', 'name']]]);
  const built = catalogueModule(small, { ids, range: [0, 3], positional });
  assert.deepEqual(await run(built), { 0: 'Removed {1} from {0}.', 1: { one: '{0} job of {1}', other: '{0} jobs of {1}' }, 2: 'Kept {name}.', 'd.w': 'Hello {name}' });
  // A placeholder the order hasn't, and a text that says a number in braces itself, are refused.
  assert.throws(() => catalogueModule(small, { ids, range: [0, 3], positional: new Map([[0, ['name']]]) }), /a placeholder \{target\} that its calls' params don't/);
  assert.throws(() => catalogueModule({ 'a.x': 'Press {0}' }, { ids: new Map([['a.x', 0]]), range: [0, 1], positional }), /holds a number in braces/);
});
