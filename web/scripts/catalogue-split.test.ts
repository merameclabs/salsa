// The app's words load with the views that use them (catalogue-split.ts, and catalogue-tree.ts's
// plugin with `split`).

import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';

import { en } from '../app/src/messages/en.ts';
import { type KeyCall, type ModuleFacts, moduleFacts, numberedKeys, positionalParams, splitApp, splitCatalogue, staticModules } from './catalogue-split.ts';
import { catalogueAsTree } from './catalogue-tree.ts';

const KEYS = ['a.x', 'a.y', 'kind.ssh', 'kind.rdp', 'error.not_found', 'error.other', 'b.only', 'c.shared', 'd.unnamed'];

test('a module names a key by its literal, a prefix ending in a dot, a template head and codeText', () => {
  const src = [
    "import type { T } from './types.ts';",
    "import { t, codeText } from './messages/index.ts';",
    "export { x } from './x.ts';",
    "type K = 'b.only' | `c.${string}`;",
    'interface I { k: \'b.only\' }',
    "const v: 'c.shared' = null as never;",
    "export const A = () => <p title={t('a.x')}>{t(`kind.${k}` as never)}{codeText('error', c)}</p>;",
    "const lazy = import('./lazy.tsx');",
    "const label = 'a.' + n; const css = `${w}px`; const sentence = 'a.y is not here';",
  ].join('\n');
  const f = moduleFacts('/app/m.tsx', src, KEYS);
  assert.deepEqual(f.imports, ['./messages/index.ts', './x.ts']);
  assert.deepEqual(f.dynamic, ['./lazy.tsx']);
  assert.deepEqual([...f.keys].sort(), ['a.x', 'a.y', 'error.not_found', 'error.other', 'kind.rdp', 'kind.ssh']);
});

test("a key built with no literal head, a codeText of no literal and an import() of no path fail, with the file and line", () => {
  assert.throws(() => moduleFacts('/app/m.ts', "\nt(`${group}.title`);", KEYS), /\/app\/m\.ts:2: t\(\) of a key built with no literal head/);
  assert.throws(() => moduleFacts('/app/m.ts', 'has(`x${a}`);', KEYS), /has\(\) of a key built with no literal head/);
  assert.throws(() => moduleFacts('/app/m.ts', 'codeText(prefix, code);', KEYS), /codeText\(\) of a prefix that isn't a literal/);
  assert.throws(() => moduleFacts('/app/m.ts', 'import(where);', KEYS), /import\(\) of no literal path/);
  // A template's later text names nothing, but isn't refused outside t() and has().
  assert.equal(moduleFacts('/app/m.ts', 'const v = `${a}.${b}`;', KEYS).keys.size, 0);
});

test("a key is direct when the module names it only as a t() call's key", () => {
  const src = [
    "import { t, has } from './messages/index.ts';",
    "t(c ? 'a.x' : ('a.y' as MessageKey));",
    "t('b.only', { n: 1 });",
    "const l = 'c.shared'; t(l); t('c.shared');",
    "has('error.other'); t('error.other');",
    "t('kind.ssh'); const label = { kind: 'kind.ssh' };",
    "t(`kind.${k}`);",
    "f('d.unnamed');",
  ].join('\n');
  const f = moduleFacts('/app/m.tsx', src, KEYS);
  assert.deepEqual([...f.direct].sort(), ['a.x', 'a.y', 'b.only']);
  assert.ok(f.keys.has('c.shared') && f.keys.has('error.other') && f.keys.has('d.unnamed') && f.keys.has('kind.rdp'));
});

test('a module that imports MessageKey holds keys as values: direct, unless read as text', () => {
  const src = [
    "import { type MessageKey, t, has } from './messages/index.ts';",
    "const TABLE = [['x', 'a.x']] as const satisfies readonly (readonly [string, MessageKey])[];",
    "const of = (k: string): MessageKey => (k === 'kind.ssh' ? 'a.y' : 'b.only');",
    "has('error.other'); set('c.shared'); t(`kind.${k}`);",
  ].join('\n');
  const f = moduleFacts('/app/m.tsx', src, KEYS);
  assert.ok(f.typed);
  assert.deepEqual([...f.direct].sort(), ['a.x', 'a.y', 'b.only', 'c.shared']);
  assert.equal(moduleFacts('/app/m.tsx', src.replace('type MessageKey, ', ''), KEYS).direct.size, 0);
  // Whoever takes a held key gives its params by name, so its message is never one by position.
  const lone: KeyCall = { keys: ['a.x'], whole: true, params: ['n'], plain: true };
  assert.equal(positionalParams([lone], new Map([['a.x', 0]]), () => '{n}').size, 1);
  assert.equal(positionalParams([lone, ...f.calls], new Map([['a.x', 0]]), () => '{n}').size, 0);
  const ids = new Map([['a.x', 0], ['a.y', 12]]);
  assert.equal(numberedKeys('/app/m.js', "const T = [['x', 'a.x']]; const f = (k) => (k ? 'a.y' : 'b.z');", ids, new Map(), true), "const T = [['x', 0]]; const f = (k) => (k ? 12 : 'b.z');");
  for (const read of ["k === 'a.x'", "switch (k) { case 'a.x': }", "has('a.x')", "keys.includes('a.x')", "o['a.x']", "({ 'a.x': 1 })"]) {
    assert.throws(() => numberedKeys('/app/m.js', read, ids, new Map(), true), /m\.js:1: the key a\.x/, read);
  }
});

test("a template names the keys it can make: its head's, with its other texts", () => {
  const keys = ['a.b.title', 'a.c.d.title', 'a.b.text', 'a.b'];
  assert.deepEqual([...moduleFacts('/app/m.ts', 't(`a.${k}.title`);', keys).keys], ['a.b.title', 'a.c.d.title']);
});

test("the numbers: en.ts's first, each group's own next, then those of several groups; a key named any other way anywhere keeps its name", () => {
  const facts = new Map<string, ModuleFacts>([
    ['main', { imports: [], dynamic: ['p', 'q'], keys: new Set(['a.x', 'a.y']), direct: new Set(['a.x', 'a.y']) }],
    ['p', { imports: ['shared'], dynamic: [], keys: new Set(['b.only', 'kind.ssh', 'a.y']), direct: new Set(['b.only', 'kind.ssh']) }],
    ['q', { imports: ['shared'], dynamic: [], keys: new Set(['kind.rdp', 'error.other']), direct: new Set(['kind.rdp', 'error.other']) }],
    ['q2', { imports: [], dynamic: [], keys: new Set(['kind.ssh']), direct: new Set() }],
    ['shared', { imports: [], dynamic: [], keys: new Set(['c.shared']), direct: new Set(['c.shared']) }],
    ['p-too', { imports: [], dynamic: [], keys: new Set(['error.other']), direct: new Set(['error.other']) }],
  ]);
  facts.set('p', { ...facts.get('p')!, imports: ['shared', 'p-too'] });
  facts.set('q', { ...facts.get('q')!, imports: ['shared', 'q2'] });
  const split = splitCatalogue(facts, ['main'], () => false, KEYS);
  // a.y is named by p too, not as a key of t(); kind.ssh by q2 so; d.unnamed by none.
  assert.deepEqual(Object.fromEntries(split.ids), { 'a.x': 0, 'b.only': 1, 'error.other': 2, 'c.shared': 3, 'kind.rdp': 4 });
  // shared is p's and q's (the group p+q); error.other is named by p's own and q's own, and is
  // p+q's words too, which both load.
  assert.deepEqual(Object.fromEntries(split.ranges), { '': [0, 1], p: [1, 2], 'p+q': [2, 4], q: [4, 5] });
});

test("the numbers follow the modules: a module's keys in its source's order, the modules by their names", () => {
  const facts = new Map<string, ModuleFacts>([
    ['main', { imports: ['z-first', 'a-later'], dynamic: [], keys: new Set(), direct: new Set() }],
    ['z-first', { imports: [], dynamic: [], keys: new Set(['kind.rdp', 'a.y']), direct: new Set(['kind.rdp', 'a.y']) }],
    ['a-later', { imports: [], dynamic: [], keys: new Set(['kind.ssh', 'a.y', 'a.x']), direct: new Set(['kind.ssh', 'a.y', 'a.x']) }],
  ]);
  // Not KEYS' order (a.x, a.y, kind.ssh, kind.rdp), nor the imports': a-later's three, then z-first's own.
  assert.deepEqual(Object.fromEntries(splitCatalogue(facts, ['main'], () => false, KEYS).ids), { 'kind.ssh': 0, 'a.y': 1, 'a.x': 2, 'kind.rdp': 3 });
});

test("a module's t() calls: their keys, whether those are the whole key, and their params as written", () => {
  const src = [
    "t('a.x');",
    "t(c ? 'a.x' : 'a.y', { name, 'target': row.target.name });",
    "t(c ? 'a.x' : other, { name });",
    "t('b.only', params);",
    "t('b.only', { ...rest, name });",
    "t('b.only', { name: label(), n: i++ });",
    "t('b.only', { [k]: 1 }); t('b.only', { name, name: 2 }); t('b.only', {}, 3);",
    "t(key, { name });",
  ].join('\n');
  assert.deepEqual(moduleFacts('/app/m.tsx', src, KEYS).calls, [
    { keys: ['a.x'], whole: true, params: [], plain: true },
    { keys: ['a.x', 'a.y'], whole: true, params: ['name', 'target'], plain: true },
    { keys: ['a.x'], whole: false, params: ['name'], plain: true },
    { keys: ['b.only'], whole: true, params: null, plain: false },
    { keys: ['b.only'], whole: true, params: null, plain: false },
    { keys: ['b.only'], whole: true, params: ['name', 'n'], plain: false },
    { keys: ['b.only'], whole: true, params: null, plain: false },
    { keys: ['b.only'], whole: true, params: null, plain: false },
    { keys: ['b.only'], whole: true, params: null, plain: false },
  ] satisfies KeyCall[]);
});

test("a numbered message takes its params by position when every call of it can give them so", () => {
  const messages: Record<string, string | { one: string; other: string }> = {
    'rm.done': 'Removed {name} from {target}.',
    'rm.ask': 'Remove {name} from {target}?',
    'jobs.count': { one: '{count} job of {name}', other: '{count} jobs of {name}' },
    'var.given': 'Kept {name}.',
    'extra.given': 'Lost {name}.',
    'mixed.a': 'A {name}',
    'mixed.b': 'B {other}',
    'named.too': 'N {name}',
    'moved.call': 'M {a} {b}',
    'none.taken': 'Plain',
    'twice.a': 'T {x}',
  };
  const ids = new Map(['rm.done', 'rm.ask', 'jobs.count', 'var.given', 'extra.given', 'mixed.a', 'mixed.b', 'moved.call', 'none.taken', 'twice.a'].map((k, i) => [k, i] as const));
  // twice.b has twice.a's message, and its number.
  ids.set('twice.b', ids.get('twice.a')!);
  messages['twice.b'] = 'T {x}';
  const call = (keys: string[], params: string[] | null, more: Partial<KeyCall> = {}): KeyCall => ({ keys, whole: true, params, plain: true, ...more });
  const calls = [
    // Two of three calls write the target first: that is rm.done's order, and rm.ask's, whose
    // one call shares it with rm.done's.
    call(['rm.done'], ['target', 'name']),
    call(['rm.done'], ['name', 'target']),
    call(['rm.done', 'rm.ask'], ['target', 'name']),
    // A plural's count is first, wherever the call wrote it.
    call(['jobs.count'], ['name', 'count']),
    // Params in a variable; a param with no placeholder; one call for two messages of other
    // placeholders; a key that isn't whole; a call with a key that keeps its name.
    call(['var.given'], null),
    call(['extra.given'], ['name', 'count']),
    call(['mixed.a', 'mixed.b'], ['name']),
    call(['twice.a'], ['x'], { whole: false }),
    call(['twice.b'], ['x']),
    call(['named.too', 'none.taken']),
    // Its calls write two orders, and the one that would be moved calls a function.
    call(['moved.call'], ['a', 'b']),
    call(['moved.call'], ['a', 'b']),
    call(['moved.call'], ['b', 'a'], { plain: false }),
  ];
  const positional = positionalParams(calls, ids, (k) => messages[k]!);
  assert.deepEqual(Object.fromEntries(positional), { 0: ['target', 'name'], 1: ['target', 'name'], 2: ['count', 'name'] });
  // Without the call that can't be moved, moved.call is one too, in its calls' order.
  assert.deepEqual(positionalParams(calls.slice(0, -1), ids, (k) => messages[k]!).get(ids.get('moved.call')!), ['a', 'b']);
  // A message that loses its place takes the others of its calls with it.
  const chained = positionalParams([call(['rm.done', 'rm.ask'], ['name', 'target']), call(['rm.ask'], null)], ids, (k) => messages[k]!);
  assert.equal(chained.size, 0);
});

test("numberedKeys gives a positional message's params by position, the inner calls' too, and refuses a call that can't", () => {
  const ids = new Map([['a.x', 0], ['a.y', 1], ['b.only', 2], ['kind.ssh', 3]]);
  const positional = new Map([[0, ['target', 'name']], [1, ['target', 'name']], [2, ['count']]]);
  const code = "t(c ? 'a.x' : 'a.y', { name: t('b.only', { count: n }), target });\nt('kind.ssh', { name });\nt('b.only', { 'count': rows.length });";
  assert.equal(numberedKeys('/app/m.js', code, ids, positional), 't(c ? 0 : 1, [target, t(2, n)]);\nt(3, { name });\nt(2, rows.length);');
  for (const bad of ["t('a.x', params);", "t('a.x', { name });", "t(c ? 'a.x' : 'kind.ssh', { name, target });", "t(c ? 'a.x' : k, { name, target });", "t('a.x');"]) {
    assert.throws(() => numberedKeys('/app/m.js', `f();\n${bad}`, ids, positional), /m\.js:2: this t\(\) call's message takes its params by position/, bad);
  }
});

test('numberedKeys writes the keys of t() calls as numbers, and refuses a numbered key anywhere else', () => {
  const ids = new Map([['a.x', 0], ['a.y', 12]]);
  const code = "const s = '·—é';\nt('a.x'); t(c ? 'a.y' : 'b.z', { n: 1 }); t(`a.x`); f('b.z');";
  assert.equal(numberedKeys('/app/m.js', code, ids), "const s = '·—é';\nt(0); t(c ? 12 : 'b.z', { n: 1 }); t(`a.x`); f('b.z');");
  assert.throws(() => numberedKeys('/app/m.js', "t('a.x');\nconst k = { 'a.y': 1 };", ids), /\/app\/m\.js:2: the key a\.y is a number in the build/);
  assert.throws(() => numberedKeys('/app/m.js', "has('a.x');", ids), /m\.js:1: the key a\.x/);
  assert.equal(numberedKeys('/app/m.js', 'export {};', ids), 'export {};');
});

test("the entry's keys and the unnamed stay; a lazily loaded group's load with it, a shared module's with each", () => {
  const facts = new Map<string, ModuleFacts>([
    ['main', { imports: ['shell'], dynamic: ['p'], keys: new Set(['a.x']) }],
    ['shell', { imports: [], dynamic: ['q'], keys: new Set(['a.y']) }],
    ['ds', { imports: ['ds-dep'], dynamic: [], keys: new Set() }],
    ['ds-dep', { imports: [], dynamic: [], keys: new Set(['kind.ssh']) }],
    ['p', { imports: ['p1', 'shared'], dynamic: [], keys: new Set(['b.only', 'a.x']) }],
    ['p1', { imports: [], dynamic: [], keys: new Set() }],
    ['q', { imports: ['shared'], dynamic: [], keys: new Set(['kind.rdp']) }],
    ['shared', { imports: [], dynamic: [], keys: new Set(['c.shared']) }],
    ['dead', { imports: [], dynamic: [], keys: new Set(['error.other']) }],
  ]);
  const split = splitCatalogue(facts, ['main'], (f) => f === 'ds', KEYS);
  // error.other is named only by a module nothing loads: as good as unnamed.
  assert.deepEqual([...split.core].sort(), ['a.x', 'a.y', 'd.unnamed', 'error.not_found', 'error.other', 'kind.ssh']);
  assert.deepEqual(
    [...split.groups].map(([id, words]) => [id, [...words].sort()]).sort(),
    [['p', ['b.only']], ['q', ['kind.rdp']], ['p+q', ['c.shared']]].sort(),
  );
  assert.deepEqual(Object.fromEntries(split.modules), { p: ['p'], q: ['q'], shared: ['p+q'] });
  assert.ok(!split.reached.has('dead') && split.reached.has('p1'));
});

test("keys of one message share a number when en.ts's list or the group's own has it; two groups' don't", () => {
  const facts = new Map<string, ModuleFacts>([
    ['main', { imports: [], dynamic: ['p', 'q'], keys: new Set(['a.x', 'a.y']), direct: new Set(['a.x', 'a.y']) }],
    ['p', { imports: [], dynamic: [], keys: new Set(['b.only', 'c.shared', 'kind.ssh']), direct: new Set(['b.only', 'c.shared', 'kind.ssh']) }],
    ['q', { imports: [], dynamic: [], keys: new Set(['kind.rdp', 'error.other']), direct: new Set(['kind.rdp', 'error.other']) }],
  ]);
  // a.x and a.y: en.ts's, one message. b.only: p's, en.ts's message. c.shared and kind.ssh: p's,
  // one message. kind.rdp: q's, the same message as p's two, which q doesn't load.
  const messages: Record<string, string> = { 'a.x': 'Cancel', 'a.y': 'Cancel', 'b.only': 'Cancel', 'c.shared': 'Name', 'kind.ssh': 'Name', 'kind.rdp': 'Name', 'error.other': 'Other' };
  const keys = Object.keys(messages);
  const split = splitCatalogue(facts, ['main'], () => false, keys, (k) => messages[k]!);
  assert.deepEqual(Object.fromEntries(split.ids), { 'a.x': 0, 'a.y': 0, 'b.only': 0, 'c.shared': 1, 'kind.ssh': 1, 'kind.rdp': 2, 'error.other': 3 });
  assert.deepEqual(Object.fromEntries(split.ranges), { '': [0, 1], p: [1, 2], q: [2, 4] });
  // Without the messages, each key its own.
  assert.equal(new Set(splitCatalogue(facts, ['main'], () => false, keys).ids.values()).size, keys.length);
});

test("a key several groups name is carried once: by the group they share, when it has modules, else by en.ts", () => {
  const facts = new Map<string, ModuleFacts>([
    ['main', { imports: [], dynamic: ['p', 'q', 'r'], keys: new Set() }],
    ['p', { imports: ['shared'], dynamic: [], keys: new Set(['b.only', 'kind.ssh']) }],
    ['q', { imports: ['shared'], dynamic: [], keys: new Set(['kind.ssh', 'kind.rdp']) }],
    ['r', { imports: [], dynamic: [], keys: new Set(['kind.rdp']) }],
    ['shared', { imports: [], dynamic: [], keys: new Set(['c.shared']) }],
  ]);
  const split = splitCatalogue(facts, ['main'], () => false, KEYS);
  // kind.ssh: p's and q's, which share p+q (shared's group). kind.rdp: q's and r's, which share none.
  assert.deepEqual(
    [...split.groups].map(([id, words]) => [id, [...words].sort()]).sort(),
    [['p', ['b.only']], ['p+q', ['c.shared', 'kind.ssh']]].sort(),
  );
  assert.ok(split.core.has('kind.rdp') && !split.core.has('kind.ssh'));
  assert.deepEqual(Object.fromEntries(split.modules), { p: ['p', 'p+q'], q: ['p+q'], shared: ['p+q'] });
  assert.deepEqual([...split.shared], ['shared']);
});

test("the app's split: the entry keeps under a fifth of the keys, and every module's are where it runs", () => {
  const src = path.join(import.meta.dirname, '..', 'app', 'src');
  const keys = Object.keys(en);
  const split = splitApp(src, [path.join(src, 'main.tsx'), path.join(src, 'frame', 'main.ts')], (f) => /\/app\/src\/(ds\/|when\.ts$)/.test(f), keys);
  assert.ok(split.core.size < keys.length / 5, `the entry keeps ${split.core.size} of ${keys.length}`);
  for (const id of ['admin/views.tsx', 'person-views.ts']) {
    assert.ok([...split.groups.keys()].some((g) => g.split('+').includes(path.join(src, id))), `a group of ${id}`);
  }
  assert.ok(split.core.has('nav.home') && split.core.has('sign-in.title') && split.core.has('error.network'));
  assert.ok(!split.core.has('gallery.text'), "an admin page's words leave the entry");
  const person = [...split.groups].find(([id]) => id === path.join(src, 'person-views.ts'))?.[1];
  assert.ok(person !== undefined && [...person].some((k) => k.startsWith('runs.')), "the runs' words load with the person's views");
  // The workspace is in the person's views' chunk (views/chunk.tsx), and so are its words.
  assert.ok([...person].some((k) => k.startsWith('session.')), "the workspace's words load with the person's views");
  // Most keys are numbered; a key the server's codes reach (codeText) never is.
  assert.ok(split.ids.size > keys.length / 2, `${split.ids.size} of ${keys.length} keys are numbered`);
  assert.ok(![...split.ids.keys()].some((k) => k.startsWith('error.')));
  assert.equal(new Set(split.ids.values()).size, split.ids.size);
  // With the messages, a number is one message's, in en.ts's range or the range of the key's own words.
  const message = (k: string) => JSON.stringify(en[k as keyof typeof en]);
  const shared = splitApp(src, [path.join(src, 'main.tsx'), path.join(src, 'frame', 'main.ts')], (f) => /\/app\/src\/(ds\/|when\.ts$)/.test(f), keys, message);
  assert.ok(new Set(shared.ids.values()).size < shared.ids.size, 'some keys share a number');
  const byNumber = new Map<number, string>();
  const rangeOf = (k: string) => (shared.core.has(k) ? '' : [...shared.groups].find(([, words]) => words.has(k))![0]);
  for (const [k, n] of shared.ids) {
    assert.equal(byNumber.get(n) ?? message(k), message(k), `${k}'s number ${n} is another message's`);
    byNumber.set(n, message(k));
    const inRange = (range: string) => {
      const [first, after] = shared.ranges.get(range)!;
      return n >= first && n < after;
    };
    assert.ok(inRange('') || inRange(rangeOf(k)), `${k}'s number ${n} is neither en.ts's nor its words'`);
  }
  // Most messages with params take them by position, each with every placeholder it has.
  const positional = positionalParams(shared.calls, shared.ids, (k) => en[k as keyof typeof en]);
  const withParams = [...byNumber].filter(([, m]) => /\{[a-z][a-z0-9_]*\}/.test(m));
  assert.ok(positional.size > withParams.length * 0.8, `${positional.size} of ${withParams.length} numbered messages with params take them by position`);
  for (const [n, order] of positional) {
    const names = [...new Set([...byNumber.get(n)!.matchAll(/\{([a-z][a-z0-9_]*)\}/g)].map((m) => m[1]))].sort();
    assert.deepEqual([...order].sort(), names, `number ${n}'s order`);
    if (byNumber.get(n)!.startsWith('{"one":')) assert.equal(order[0], 'count', `number ${n} is a plural`);
  }
});

test("the entry's static modules: main.tsx and what it imports, not a view it loads lazily nor the catalogue", () => {
  const src = path.join(import.meta.dirname, '..', 'app', 'src');
  const entry = staticModules(src, [path.join(src, 'main.tsx')]);
  for (const f of ['main.tsx', 'views/shell.tsx', 'routes.ts', 'ds/button.tsx']) assert.ok(entry.has(path.join(src, f)), f);
  for (const f of ['admin/views.tsx', 'person-views.ts', 'workspace/workspace.tsx', 'messages/en.ts', 'frame/main.ts']) assert.equal(entry.has(path.join(src, f)), false, f);
});

test('the plugin keeps the entry\'s keys in en.ts, and a lazily loaded module imports its words, which add theirs', async () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'catalogue-split-'));
  try {
    const src = path.join(dir, 'app', 'src');
    mkdirSync(path.join(src, 'messages'), { recursive: true });
    const catalogue = "export const en = { 'a.x': 'X', 'b.y': 'Y', 'c.one': { one: '{count} c', other: '{count} cs' }, 'd.z': 'Z' } as const;";
    writeFileSync(path.join(src, 'messages', 'en.ts'), catalogue);
    writeFileSync(path.join(src, 'messages', 'index.ts'), 'export function t(k: string) { return k; }');
    writeFileSync(path.join(src, 'main.tsx'), "import { t } from './messages/index.ts';\nt('a.x');\nexport const v = import('./lazy.tsx');");
    const lazy = "import { t } from './messages/index.ts';\nimport './more.ts';\nexport const w = [t('b.y'), t(`c.${'one'}`)];";
    writeFileSync(path.join(src, 'lazy.tsx'), lazy);
    writeFileSync(path.join(src, 'more.ts'), 'export {};');
    type Ctx = { error(message: string): never };
    type Hooks = {
      buildStart(): Promise<void>;
      resolveId(id: string): string | null;
      load(id: string): { code: string } | null;
      transform(this: Ctx, code: string, id: string): Promise<{ code: string } | null>;
    };
    const plugin = catalogueAsTree({ srcDir: src, entries: [path.join(src, 'main.tsx')], entryAlso: /\/ds\// }) as unknown as Hooks;
    const ctx: Ctx = { error: (message) => { throw new Error(message); } };
    await plugin.buildStart();
    const built = (await plugin.transform.call(ctx, catalogue.replace(' as const', ''), path.join(src, 'messages', 'en.ts')))!.code;
    const mod = async (code: string) => (await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`)) as Record<string, unknown>;
    const entry = await mod(built);
    // a.x and b.y are named only as t()'s keys: numbers, the entry's first. c.one is named by a
    // template, and d.z by no module: their names stay.
    assert.deepEqual(entry['en'], { 0: 'X', 'd.z': 'Z' });
    const main = (await plugin.transform.call(ctx, "import { t } from './messages/index.ts';\nt('a.x');\nexport const v = import('./lazy.tsx');", path.join(src, 'main.tsx')))!.code;
    assert.match(main, /\nt\(0\);\n/);
    assert.equal(await plugin.transform.call(ctx, 'export {};', path.join(src, 'more.ts')), null);
    const transformed = (await plugin.transform.call(ctx, lazy, path.join(src, 'lazy.tsx')))!.code;
    const words = /^import "(salsa-words:[^"]+)";\n/.exec(transformed);
    assert.ok(words !== null, transformed);
    assert.match(transformed, /\[t\(1\), t\(`c\.\$\{'one'\}`\)\]/);
    assert.equal(words[1], 'salsa-words:lazy.tsx');
    const id = plugin.resolveId(words[1]!)!;
    const loaded = plugin.load(id)!.code;
    assert.match(loaded, new RegExp(`from ${JSON.stringify(path.join(src, 'messages', 'en.ts')).replaceAll('\\', '\\\\')}`));
    // Run against the entry's module as the browser would: the words join the same object.
    const here = `data:text/javascript;base64,${Buffer.from(built).toString('base64')}`;
    const both = await mod(`${loaded.replace(/from "[^"]+"/, `from ${JSON.stringify(here)}`)}\nexport { en } from ${JSON.stringify(here)};`);
    assert.deepEqual(both['en'], { 0: 'X', 'd.z': 'Z', 1: 'Y', 'c.one': { one: '{count} c', other: '{count} cs' } });
    // A numbered key's literal anywhere but a t() call's key fails the build.
    await assert.rejects(async () => plugin.transform.call(ctx, "export const k = 'b.y';", path.join(src, 'lazy.tsx')), /lazy\.tsx:1: the key b\.y is a number in the build/);
    // A module of the app the split never read fails the build.
    await assert.rejects(async () => plugin.transform.call(ctx, '', path.join(src, 'unread.ts')), /the catalogue's split never reached it/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
