// bundle-size.mjs's parts (`just bundle-size`), run by checks/app/gate.sh's bundle-size.unit.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';

import { changeLines, changes, distFile, entryChunks, everyLimit, htmlRoots, limits, modulesOf, NEAR, options, partsOf, report, roomOf, sameHeader, shortId, staleAssets, staleness, twice, unhashed } from './bundle-size.mjs';

const GATE = path.join(import.meta.dirname, '..', '..', 'checks', '53-the-app-shell-design-system', 'gate.sh');

test("the limits are gate 53's metric bundle lines", () => {
  const found = limits(readFileSync(GATE, 'utf8'));
  assert.deepEqual(
    found.map((l) => l.field),
    ['app_entry_js_kb', 'app_js_kb', 'app_css_kb'],
  );
  assert.equal(found.find((l) => l.field === 'app_entry_js_kb').limit, 60);
  assert.ok(found.every((l) => l.unit === 'kB' && l.limit > 0));
  assert.throws(() => limits('budget bundle -- bash x\n'), /no `metric bundle` line/);
});

test("every budget is the app's and then the packages', each limit its gate's own line", () => {
  const all = everyLimit();
  assert.deepEqual(
    all.map((l) => l.field),
    ['app_entry_js_kb', 'app_js_kb', 'app_css_kb', 'client_js_kb', 'client_wasm_kb', 'elements_js_kb', 'page_wasm_kb'],
  );
  const packages = readFileSync(path.join(GATE, '..', '..', '52-embeddable-viewer-the-client-library', 'gate.sh'), 'utf8');
  for (const key of ['client_js_kb', 'client_wasm_kb', 'elements_js_kb', 'page_wasm_kb']) {
    const line = new RegExp(`^metric bundle ${key} \\.${key} le ([\\d.]+) kB `, 'm').exec(packages);
    assert.ok(line, `gate 52 has a line for ${key}`);
    assert.equal(all.find((l) => l.key === key).limit, Number(line[1]), key);
  }
  assert.throws(() => limits('', "gate 52's"), /gate 52's gate\.sh has no `metric bundle` line/);
});

const chunk = (fileName, imports, extra = {}) => ({ fileName, name: fileName.replace(/-.*/, ''), isEntry: false, imports, modules: {}, ...extra });

test("the entry is what index.html loads and what that imports statically, each once, and nothing it imports lazily", () => {
  const chunks = new Map(
    [
      chunk('lists-l.js', []),
      chunk('ds-b.js', ['lists-l.js', 'api-c.js'], { dynamicImports: ['views-d.js'] }),
      chunk('api-c.js', []),
      chunk('views-d.js', ['ds-b.js']),
      chunk('frame-e.js', ['ds-b.js'], { isEntry: true, name: 'frame' }),
    ].map((c) => [c.fileName, c]),
  );
  const html = '<script type="module" crossorigin src="/app/lists-l.js"></script>\n<script type="module" crossorigin src="/app/ds-b.js"></script>\n<link rel="modulepreload" crossorigin href="/app/api-c.js">';
  assert.deepEqual(htmlRoots(html), ['lists-l.js', 'ds-b.js', 'api-c.js']);
  assert.deepEqual(entryChunks(chunks, htmlRoots(html)), ['lists-l.js', 'ds-b.js', 'api-c.js']);
  assert.deepEqual(entryChunks(chunks, ['frame-e.js']), ['frame-e.js', 'ds-b.js', 'lists-l.js', 'api-c.js']);
  assert.throws(() => entryChunks(chunks, []), /index\.html loads no module/);
  assert.throws(() => entryChunks(new Map([['a.js', chunk('a.js', ['gone.js'])]]), ['a.js']), /gone\.js, which the entry loads, isn't in the bundle/);
});

test("a chunk's modules come largest first, by what moving each out saves", async () => {
  const words = (n, seed) => Array.from({ length: n }, (_, i) => `w${(i * 7919 + seed) % 100003}`).join(' ');
  const modules = await modulesOf({
    modules: {
      '/r/web/app/src/small.ts': { code: 'export const a = 1;', renderedLength: 19 },
      '/r/web/app/src/big.ts': { code: words(2000, 1), renderedLength: 99 },
      '/r/web/app/src/none.ts': { code: null, renderedLength: 0 },
      '/r/web/app/src/mid.ts': { code: words(200, 5), renderedLength: 50 },
    },
  });
  assert.deepEqual(
    modules.map((m) => m.id),
    ['/r/web/app/src/big.ts', '/r/web/app/src/mid.ts', '/r/web/app/src/small.ts'],
  );
  assert.ok(modules.every((m) => m.alone > 0 && m.saves <= m.alone + 32), JSON.stringify(modules));
  assert.equal(modules[0].rendered, 99);
});

test('a module is named from web/, or by its package', () => {
  const web = path.join(import.meta.dirname, '..');
  assert.equal(shortId(path.join(web, 'app', 'src', 'main.tsx')), 'app/src/main.tsx');
  assert.equal(shortId(path.join(web, 'node_modules', 'preact', 'dist', 'preact.mjs')), 'preact/dist/preact.mjs');
  assert.equal(shortId('\0vite/preload-helper.js'), 'vite/preload-helper.js');
  assert.equal(shortId(path.join(web, 'app', 'src', 'x.css') + '?inline'), 'app/src/x.css');
});

const BUDGET = [
  { key: 'app_entry_js_kb', field: 'app_entry_js_kb', limit: 60, unit: 'kB' },
  { key: 'app_js_kb', field: 'app_js_kb', limit: 200, unit: 'kB' },
];
const ENTRY = [{ file: 'assets/index-a.js', gzip: 30000 }];
const MODULES = Array.from({ length: 20 }, (_, i) => ({ id: `/r/m${i}.ts`, alone: 2000 - i, saves: 1900 - i, chunk: 'index-a.js' }));

test('the report gives each size its room, the entry and its 15 largest modules', () => {
  const { lines, ok } = report({ sizes: { app_entry_js_kb: 54.281, app_js_kb: 188.9 }, budget: BUDGET, parts: { app_entry_js_kb: { files: ENTRY, modules: MODULES } }, all: false });
  assert.equal(ok, true);
  assert.match(lines[0], /^app_entry_js_kb +54\.281 kB of 60 kB: 5\.719 kB of room$/);
  assert.match(lines[1], /11\.100 kB of room$/);
  assert.ok(lines.some((l) => l.includes('assets/index-a.js 30.000 kB')));
  assert.equal(lines.filter((l) => /\(index-a\.js\)$/.test(l)).length, 15);
  assert.match(lines.at(-1), /… and 5 more \(--all\)/);
  const every = report({ sizes: { app_entry_js_kb: 1, app_js_kb: 1 }, budget: BUDGET, parts: { app_entry_js_kb: { files: ENTRY, modules: MODULES } }, all: true });
  assert.equal(every.lines.filter((l) => /\(index-a\.js\)$/.test(l)).length, 20);
});

test('a size over its limit says by how much, and fails; a size missing is an error', () => {
  const { lines, ok } = report({ sizes: { app_entry_js_kb: 60.011, app_js_kb: 100 }, budget: BUDGET, parts: { app_entry_js_kb: { files: ENTRY, modules: [] } }, all: false });
  assert.equal(ok, false);
  assert.match(lines[0], /60\.011 kB of 60 kB: OVER by 0\.011 kB$/);
  assert.throws(() => report({ sizes: { app_entry_js_kb: 1 }, budget: BUDGET, parts: { app_entry_js_kb: { files: ENTRY, modules: [] } }, all: false }), /printed no app_js_kb/);
});

test("web/dist/app that isn't this build is named, with what differs", () => {
  const html = '<script type="module" crossorigin src="/app/assets/lists-l.js"></script><script type="module" crossorigin src="/app/assets/ds-a.js"></script>\n<link rel="modulepreload" crossorigin href="/app/assets/api-b.js">';
  const files = ['assets/lists-l.js', 'assets/ds-a.js', 'assets/api-b.js'];
  assert.deepEqual(staleness(html, html, files, () => true), []);
  assert.deepEqual(staleness(html, html.replace('ds-a.js', 'ds-z.js'), files, () => true), [
    'its index.html loads assets/lists-l.js, assets/ds-a.js, assets/api-b.js, this build assets/lists-l.js, assets/ds-z.js, assets/api-b.js',
  ]);
  assert.deepEqual(staleness('', html, files, () => true), ['its index.html loads no module, this build assets/lists-l.js, assets/ds-a.js, assets/api-b.js']);
  assert.deepEqual(staleness(html, html, files, (f) => f !== 'assets/api-b.js'), ['it has no assets/api-b.js']);
});

test('a budget with under 2% of its limit left is NEAR, and one at 2% or over its limit is not', () => {
  assert.equal(NEAR, 0.02);
  assert.equal(roomOf(196.156, 200).near, true);
  assert.equal(roomOf(196, 200).near, false);
  assert.equal(roomOf(195.999, 200).near, false);
  assert.equal(roomOf(196.001, 200).near, true);
  assert.deepEqual({ over: roomOf(200, 200).over, near: roomOf(200, 200).near }, { over: false, near: true });
  assert.equal(roomOf(200.001, 200).over, true);
  const { lines, ok } = report({ sizes: { app_entry_js_kb: 56.203, app_js_kb: 196.156 }, budget: BUDGET, all: false });
  assert.equal(ok, true);
  assert.match(lines[0], /^app_entry_js_kb +56\.203 kB of 60 kB: 3\.797 kB of room$/);
  assert.match(lines[1], /^app_js_kb +196\.156 kB of 200 kB: 3\.844 kB of room NEAR \(1\.9% of the limit, under 2%\)$/);
  assert.equal(lines.length, 2, 'a budget with no part has its line alone');
  const over = report({ sizes: { app_entry_js_kb: 1, app_js_kb: 200.5 }, budget: BUDGET, all: false });
  assert.match(over.lines[1], /OVER by 0\.500 kB$/);
  assert.doesNotMatch(over.lines[1], /NEAR/);
});

test("a package's dist file is known by its path", () => {
  assert.deepEqual(distFile('/r/web/packages/elements/dist/salsa-lists.js'), ['elements', 'salsa-lists.js']);
  assert.deepEqual(distFile('/r/web/packages/client/dist/salsa-client.js?v=1'), ['client', 'salsa-client.js']);
  assert.equal(distFile('/r/web/packages/elements/src/lists.ts'), null);
  assert.equal(distFile('/r/web/packages/elements/dist/types/index.d.ts'), null);
  assert.equal(distFile('/r/web/node_modules/preact/dist/preact.mjs'), null);
});

// A build with a module in two chunks, as the app had one: two dist files of a package, each a
// module of a chunk of its own, both built from ui.ts (and one from a file the other imports).
const W = path.join(import.meta.dirname, '..'); // web/, which a module is named from
const words = (n, seed) => Array.from({ length: n }, (_, i) => `w${(i * 7919 + seed) % 100003}`).join(' ');
const LISTS = path.join(W, 'packages', 'elements', 'dist', 'salsa-lists.js');
const ELEMENTS = path.join(W, 'packages', 'elements', 'dist', 'salsa-elements.js');
const DISTS = new Map([
  [LISTS, { [`${W}/packages/elements/src/ui.ts`]: { code: words(300, 3), renderedLength: 300 }, [`${W}/packages/elements/src/targets.ts`]: { code: words(900, 7), renderedLength: 900 } }],
  [
    ELEMENTS,
    {
      [`${W}/packages/elements/src/ui.ts`]: { code: words(200, 3), renderedLength: 200 },
      [`${W}/packages/elements/src/agent.ts`]: { code: words(1200, 11), renderedLength: 1200 },
      [`${W}/packages/elements/src/empty.ts`]: { code: null, renderedLength: 0 },
    },
  ],
]);
const BUILD = [
  { fileName: 'assets/index-a.js', modules: { [`${W}/app/src/main.tsx`]: { code: words(400, 13), renderedLength: 400 }, [LISTS]: { code: 'minified', renderedLength: 8 } } },
  { fileName: 'assets/salsa-elements-b.js', modules: { [ELEMENTS]: { code: 'minified', renderedLength: 8 } } },
];
const built = async (dists) => (await Promise.all(BUILD.map(async (c) => (await modulesOf(c, dists)).map((m) => ({ ...m, chunk: c.fileName.replace('assets/', '') }))))).flat();

test("a package's dist file is opened into the sources it was built from", async () => {
  assert.deepEqual(
    partsOf(BUILD[0], DISTS).map((p) => [p.id, p.via]),
    [
      [`${W}/app/src/main.tsx`, undefined],
      [`${W}/packages/elements/src/ui.ts`, LISTS],
      [`${W}/packages/elements/src/targets.ts`, LISTS],
    ],
  );
  assert.deepEqual(partsOf(BUILD[0]).map((p) => p.id), [`${W}/app/src/main.tsx`, LISTS], 'unopened, the dist file is one module');
  const modules = await modulesOf(BUILD[1], DISTS);
  assert.deepEqual(modules.map((m) => m.id), [`${W}/packages/elements/src/agent.ts`, `${W}/packages/elements/src/ui.ts`]);
  assert.ok(modules.every((m) => m.via === ELEMENTS && m.alone > 0));
});

test('a module in two chunks is named, with each copy and what carrying it once saves', async () => {
  const copies = twice(await built(DISTS));
  assert.equal(copies.length, 1);
  const [ui] = copies;
  assert.equal(ui.id, `${W}/packages/elements/src/ui.ts`);
  assert.deepEqual(ui.copies.map((c) => [c.chunk, c.via]), [['index-a.js', LISTS], ['salsa-elements-b.js', ELEMENTS]]);
  assert.ok(ui.copies[0].alone > ui.copies[1].alone, 'the larger copy first');
  assert.equal(ui.extra, ui.copies[1].alone, 'every copy but the largest');
  assert.deepEqual(twice(await built(new Map())), [], 'unopened, the two dist files share no module');
  // Three copies, and two modules: the most bytes first.
  const three = twice([
    { id: 'a', alone: 50, chunk: 'x.js' },
    { id: 'b', alone: 900, chunk: 'x.js' },
    { id: 'a', alone: 70, chunk: 'y.js' },
    { id: 'b', alone: 800, chunk: 'z.js' },
    { id: 'a', alone: 60, chunk: 'z.js' },
    { id: 'c', alone: 5000, chunk: 'z.js' },
  ]);
  assert.deepEqual(three.map((c) => [c.id, c.extra, c.copies.map((x) => x.chunk)]), [
    ['b', 800, ['x.js', 'z.js']],
    ['a', 110, ['y.js', 'z.js', 'x.js']],
  ]);
});

test("the report lists, for app_js_kb, its chunks' largest modules and the module in two chunks", async () => {
  const modules = (await built(DISTS)).sort((a, b) => b.saves - a.saves);
  const parts = {
    app_js_kb: { files: BUILD.map((c, i) => ({ file: c.fileName, gzip: 9000 - i })), modules },
    app_css_kb: { files: [{ file: 'assets/ds-c.css', gzip: 4324 }], modules: [{ id: `${W}/app/src/ds/base.css`, alone: 6480, saves: 6340, chunk: 'ds-c.css' }] },
  };
  const budget = [...BUDGET, { key: 'app_css_kb', field: 'app_css_kb', limit: 16, unit: 'kB' }];
  const sizes = { app_entry_js_kb: 1, app_js_kb: 196.156, app_css_kb: 4.492 };
  const { lines } = report({ sizes, budget, parts, copies: twice(modules), all: false });
  const at = lines.findIndex((l) => l.startsWith('app_js_kb, '));
  assert.match(lines[at], /^app_js_kb, all of the app's JavaScript: 2 files \(gzip -9 each, the largest first\): assets\/index-a\.js 9\.000 kB, assets\/salsa-elements-b\.js 8\.999 kB$/);
  assert.match(lines[at + 1], /^Its 5 largest modules, in kB/);
  assert.match(lines[at + 3], /packages\/elements\/src\/agent\.ts \(salsa-elements-b\.js\)$/);
  const two = lines.findIndex((l) => l.startsWith('In two chunks: 1 module (app_js_kb carries every copy)'));
  assert.ok(two > at, lines.join('\n'));
  assert.match(lines[two + 2], /^ +\d+\.\d\d  packages\/elements\/src\/ui\.ts: \d+\.\d\d \(index-a\.js\), \d+\.\d\d \(salsa-elements-b\.js\)$/);
  const css = lines.findIndex((l) => l.startsWith("app_css_kb, the app's CSS: 1 file "));
  assert.ok(css > two, lines.join('\n'));
  assert.match(lines[css + 1], /^Its 1 largest CSS files, in kB: gzip -9 of each as it is written/);
  assert.match(lines[css + 3], /^ +6\.48 +6\.34  app\/src\/ds\/base\.css \(ds-c\.css\)$/);
  const none = report({ sizes, budget, parts, copies: [], all: false });
  assert.ok(none.lines.includes('No module is in two chunks.'));
  assert.ok(!none.lines.some((l) => l.startsWith('In two chunks')));
});

test('a copy of under 100 bytes, and what is past the first 15, are counted and shown by --all', () => {
  const copies = [
    { id: `${W}/app/src/big.ts`, extra: 2190, copies: [{ chunk: 'a.js', alone: 3530 }, { chunk: 'b.js', alone: 2190 }] },
    { id: '\0rolldown/runtime.js', extra: 60, copies: [{ chunk: 'a.js', alone: 70 }, { chunk: 'b.js', alone: 60 }] },
  ];
  const parts = { app_js_kb: { files: [{ file: 'assets/a.js', gzip: 1 }], modules: [] } };
  const sizes = { app_entry_js_kb: 1, app_js_kb: 1 };
  const short = report({ sizes, budget: BUDGET, parts, copies, all: false }).lines;
  assert.ok(short.some((l) => l.startsWith('In two chunks: 2 modules ')));
  assert.ok(short.some((l) => /^ +2\.19  app\/src\/big\.ts: 3\.53 \(a\.js\), 2\.19 \(b\.js\)$/.test(l)), short.join('\n'));
  assert.ok(!short.some((l) => l.includes('rolldown/runtime.js')));
  assert.match(short.at(-1), /… and 1 more, each under 0\.10 kB or past the first 15 \(--all\)/);
  const every = report({ sizes, budget: BUDGET, parts, copies, all: true }).lines;
  assert.ok(every.some((l) => /^ +0\.06  rolldown\/runtime\.js: 0\.07 \(a\.js\), 0\.06 \(b\.js\)$/.test(l)), every.join('\n'));
});

test("web/dist/app's assets that aren't this build's are named", () => {
  assert.deepEqual(staleAssets(['assets/a-1.js', 'assets/b-2.js'], ['assets/b-2.js', 'assets/a-1.js']), []);
  assert.deepEqual(staleAssets(['assets/a-1.js', 'assets/b-3.js'], ['assets/a-1.js', 'assets/b-2.js']), [
    'it has no assets/b-3.js',
    "its assets/b-2.js isn't in this build",
  ]);
});

const PACKAGES = [
  { key: 'elements_js_kb', field: 'elements_js_kb', limit: 36, unit: 'kB' },
  { key: 'client_wasm_kb', field: 'client_wasm_kb', limit: 240, unit: 'kB' },
];

test("a package's budget has its room, its dist files and their modules; WebAssembly its files alone", () => {
  const parts = {
    elements_js_kb: {
      files: [{ file: 'packages/elements/dist/salsa-elements.js', gzip: 26902 }, { file: 'packages/elements/dist/salsa-lists.js', gzip: 9095 }],
      modules: [{ id: `${W}/packages/elements/src/agent.ts`, alone: 12500, saves: 11900, chunk: 'salsa-elements.js' }],
    },
    client_wasm_kb: { files: [{ file: 'packages/client/dist/ghostty-vt.wasm', gzip: 123975 }], modules: [] },
  };
  const { lines, ok } = report({ sizes: { elements_js_kb: 35.997, client_wasm_kb: 214.74 }, budget: PACKAGES, parts, all: false });
  assert.equal(ok, true);
  assert.match(lines[0], /^elements_js_kb +35\.997 kB of 36 kB: 0\.003 kB of room NEAR \(0\.0% of the limit, under 2%\)$/);
  assert.match(lines[1], /^client_wasm_kb +214\.740 kB of 240 kB: 25\.260 kB of room$/);
  const at = lines.findIndex((l) => l.startsWith('elements_js_kb, '));
  assert.equal(lines[at], "elements_js_kb, @salsa/elements' dist JavaScript: 2 files (gzip -9 each, the largest first): packages/elements/dist/salsa-elements.js 26.902 kB, packages/elements/dist/salsa-lists.js 9.095 kB");
  assert.match(lines[at + 1], /^Its 1 largest modules, in kB: gzip -9 alone, and about what moving it out of its file saves$/);
  assert.match(lines[at + 2], /module \(file\)$/);
  assert.match(lines[at + 3], /^ +12\.50 +11\.90  packages\/elements\/src\/agent\.ts \(salsa-elements\.js\)$/);
  assert.equal(lines.at(-1), "client_wasm_kb, @salsa/client's WebAssembly modules: 1 file (gzip -9 each, the largest first): packages/client/dist/ghostty-vt.wasm 123.975 kB", 'no module under WebAssembly');
  const over = report({ sizes: { elements_js_kb: 36.004, client_wasm_kb: 1 }, budget: PACKAGES, all: false });
  assert.equal(over.ok, false, "a package's budget over its limit fails as the app's does");
  assert.match(over.lines[0], /^elements_js_kb +36\.004 kB of 36 kB: OVER by 0\.004 kB$/);
});

test("a module's first line names it from the repository's root, wherever its tree was built", async () => {
  const scratch = '/tmp/salsa-bundle-size.Ab12/against/web';
  const code = 'function a() {}\n';
  const here = sameHeader(`${W}/app/src/main.tsx`, `// web/app/src/main.tsx\n${code}`);
  assert.equal(here, `// web/app/src/main.tsx\n${code}`, 'a build run from the root is as it was');
  assert.equal(sameHeader(`${scratch}/app/src/main.tsx`, `// ../../../tmp/salsa-bundle-size.Ab12/against/web/app/src/main.tsx\n${code}`, scratch), here, "another tree's");
  assert.equal(sameHeader(`${W}/app/src/main.tsx`, `// app/src/main.tsx\n${code}`), here, 'a build run from web/');
  assert.equal(
    sameHeader(`${W}/node_modules/preact/dist/preact.mjs`, `// ../..${W}/node_modules/preact/dist/preact.mjs\n${code}`, scratch),
    `// web/node_modules/preact/dist/preact.mjs\n${code}`,
    "a dependency, which is this checkout's in any tree",
  );
  assert.equal(sameHeader(`${W}/app/src/x.css?inline`, `// web/app/src/x.css?inline\n${code}`), `// web/app/src/x.css?inline\n${code}`);
  // What isn't the bundler's line stays: a comment that names something else, code, another tree's file.
  for (const other of [`// a note\n${code}`, code, '']) assert.equal(sameHeader(`${W}/app/src/main.tsx`, other), other);
  assert.equal(sameHeader('/elsewhere/x.ts', `// ../elsewhere/x.ts\n${code}`), `// ../elsewhere/x.ts\n${code}`);
  // So a module's size is its tree's business no more.
  const sizes = async (web, header) => (await modulesOf({ modules: { [`${web}/app/src/main.tsx`]: { code: `${header}\n${words(50, 3)}`, renderedLength: 1 } } }, new Map(), web))[0].alone;
  assert.equal(await sizes(scratch, '// ../../../tmp/salsa-bundle-size.Ab12/against/web/app/src/main.tsx'), await sizes(W, '// web/app/src/main.tsx'));
});

test("a chunk two trees built alike is measured once, and each tree's answer names its own modules", async () => {
  // --against's scratch and this checkout: the same code (sameHeader's), other paths, and other
  // rendered lengths (the bundler's header counts the path). Distinct words, so no test before
  // this one measured the chunk.
  const words = (n, seed) => Array.from({ length: n }, (_, i) => `t${(i * 7907 + seed) % 99991}`).join(' ');
  const scratch = '/tmp/salsa-bundle-size.Cd34/against/web';
  const chunk = (web, extra, mid = words(300, 12)) => ({
    modules: {
      [`${web}/app/src/a.ts`]: { code: `// ${web === W ? 'web' : '../../../tmp/salsa-bundle-size.Cd34/against/web'}/app/src/a.ts\n${words(900, 11)}`, renderedLength: 10 + extra },
      [`${web}/app/src/b.ts`]: { code: mid, renderedLength: 20 + extra },
      [`${web}/packages/client/dist/salsa-client.js`]: { code: 'unread', renderedLength: 1 },
    },
  });
  const dists = (web) => new Map([[`${web}/packages/client/dist/salsa-client.js`, { [`${web}/packages/client/src/c.ts`]: { code: words(100, 13), renderedLength: 30 } }]]);
  const here = await modulesOf(chunk(W, 0), dists(W), W);
  const there = await modulesOf(chunk(scratch, 55), dists(scratch), scratch);
  const sizes = (list) => list.map((m) => [m.alone, m.saves]);
  assert.deepEqual(sizes(there), sizes(here));
  assert.deepEqual(
    there.map((m) => [m.id, m.rendered, m.via]),
    [
      [`${scratch}/app/src/a.ts`, 65, undefined],
      [`${scratch}/app/src/b.ts`, 75, undefined],
      [`${scratch}/packages/client/src/c.ts`, 30, `${scratch}/packages/client/dist/salsa-client.js`],
    ],
  );
  assert.deepEqual(here.map((m) => m.id), [`${W}/app/src/a.ts`, `${W}/app/src/b.ts`, `${W}/packages/client/src/c.ts`]);
  // A module whose code differs in the other tree is measured there: its size is its own.
  const grown = await modulesOf(chunk(scratch, 55, words(600, 12)), dists(scratch), scratch);
  assert.ok(grown[1].alone > here[1].alone, JSON.stringify(grown));
});

test("an app's file is named without its hash, a package's as it is", () => {
  assert.equal(unhashed('assets/ds-mlyRhqSG.js'), 'assets/ds-*.js');
  assert.equal(unhashed('person-views-eUl0xkKL.js', 'app_entry_js_kb'), 'person-views-*.js');
  assert.equal(unhashed('assets/ds-BW6_m-yB.css', 'app_css_kb'), 'assets/ds-*.css');
  assert.equal(unhashed('packages/elements/dist/salsa-elements.js', 'elements_js_kb'), 'packages/elements/dist/salsa-elements.js', "eight letters aren't a hash there");
  assert.equal(unhashed('assets/client-6983110f3bc6cd33/ghostty-vt.wasm', 'page_wasm_kb'), 'assets/client-6983110f3bc6cd33/ghostty-vt.wasm');
});

// Two builds: the change adds a module to the entry's chunk, grows one, drops one, and leaves the
// lazy chunk's modules alone (its bytes move all the same).
const build = (sizes, js, extra = {}) => ({
  sizes: { app_entry_js_kb: 1, app_css_kb: 4.5, ...sizes },
  parts: { app_js_kb: js, app_css_kb: { files: [{ file: 'assets/ds-c.css', gzip: 4500 }], modules: [{ id: 'app/src/ds/base.css', alone: 6480, saves: 1, chunk: 'ds-AAAAAAAA.css' }] }, ...extra },
});
const BEFORE = build(
  { app_js_kb: 100 },
  {
    files: [{ file: 'assets/ds-AAAAAAAA.js', gzip: 60000 }, { file: 'assets/views-BBBBBBBB.js', gzip: 40000 }],
    modules: [
      { id: 'app/src/main.tsx', alone: 250, saves: 1, chunk: 'ds-AAAAAAAA.js' },
      { id: 'app/src/old.ts', alone: 400, saves: 1, chunk: 'ds-AAAAAAAA.js' },
      { id: 'app/src/same.ts', alone: 900, saves: 1, chunk: 'views-BBBBBBBB.js' },
      { id: 'packages/elements/src/ui.ts', alone: 700, saves: 1, chunk: 'ds-AAAAAAAA.js' },
      { id: 'packages/elements/src/ui.ts', alone: 300, saves: 1, chunk: 'views-BBBBBBBB.js' },
    ],
  },
);
const AFTER = build(
  { app_js_kb: 100.95 },
  {
    files: [{ file: 'assets/ds-CCCCCCCC.js', gzip: 61106 }, { file: 'assets/views-DDDDDDDD.js', gzip: 39844 }],
    modules: [
      { id: 'app/src/main.tsx', alone: 280, saves: 1, chunk: 'ds-CCCCCCCC.js' },
      { id: 'app/src/new.ts', alone: 1203, saves: 1, chunk: 'ds-CCCCCCCC.js' },
      { id: 'app/src/same.ts', alone: 900, saves: 1, chunk: 'views-DDDDDDDD.js' },
      { id: 'packages/elements/src/ui.ts', alone: 700, saves: 1, chunk: 'ds-CCCCCCCC.js' },
      { id: 'packages/elements/src/ui.ts', alone: 300, saves: 1, chunk: 'views-DDDDDDDD.js' },
    ],
  },
);
const BOTH = [...BUDGET.slice(1), { key: 'app_css_kb', field: 'app_css_kb', limit: 16, unit: 'kB' }];

test('what differs between two builds is each file and module that grew or shrank, the most bytes first', () => {
  const [js, css] = changes(BEFORE, AFTER, BOTH);
  assert.deepEqual([js.key, js.was, js.now], ['app_js_kb', 100, 100.95]);
  assert.deepEqual(js.files, [
    { name: 'assets/ds-*.js', was: 60000, now: 61106, by: 1106 },
    { name: 'assets/views-*.js', was: 40000, now: 39844, by: -156 },
  ]);
  assert.deepEqual(js.modules, [
    { name: 'app/src/new.ts', was: null, now: 1203, by: 1203, in: 'ds-*.js' },
    { name: 'app/src/old.ts', was: 400, now: null, by: -400, in: 'ds-*.js' },
    { name: 'app/src/main.tsx', was: 250, now: 280, by: 30, in: 'ds-*.js' },
  ]);
  assert.deepEqual([css.files, css.modules], [[], []], "a sheet's name without its hash is the same file");
  // A module in two chunks is every copy's bytes; one that moves to another chunk hasn't changed.
  const moved = structuredClone(AFTER);
  moved.parts.app_js_kb.modules.find((m) => m.id === 'app/src/same.ts').chunk = 'ds-CCCCCCCC.js';
  moved.parts.app_js_kb.modules.at(-1).alone = 350;
  assert.deepEqual(changes(BEFORE, moved, BOTH)[0].modules.find((m) => m.name.endsWith('ui.ts')), { name: 'packages/elements/src/ui.ts', was: 1000, now: 1050, by: 50, in: 'ds-*.js, views-*.js' });
  assert.ok(!changes(BEFORE, moved, BOTH)[0].modules.some((m) => m.name === 'app/src/same.ts'));
  // A budget one build has no part of (another commit's, before the tool knew it) is its size alone.
  const [none] = changes({ sizes: { x: 1 }, parts: {} }, { sizes: { x: 2 }, parts: {} }, [{ key: 'x', field: 'x', limit: 3, unit: 'kB' }]);
  assert.deepEqual([none.was, none.now, none.files, none.modules], [1, 2, [], []]);
});

test('--against prints, per budget, what it was and is, a new module by its name and size', () => {
  const lines = changeLines(changes(BEFORE, AFTER, BOTH), { name: '9dbf5edb (the merge base of HEAD and origin/main)' });
  assert.match(lines[0], /^Since 9dbf5edb \(the merge base of HEAD and origin\/main\), in kB /);
  assert.deepEqual(lines.slice(1), [
    'app_js_kb         100.950, was 100.000: +0.950',
    '  files that grew or shrank:',
    '    +1.106  assets/ds-*.js: 60.000 to 61.106',
    '    -0.156  assets/views-*.js: 40.000 to 39.844 (none of its modules changed: the names it shares with other chunks did)',
    '  modules that grew or shrank, each with the file it is in:',
    '     +1.20  app/src/new.ts (ds-*.js): new, 1.20',
    '     -0.40  app/src/old.ts (ds-*.js): gone, was 0.40',
    '     +0.03  app/src/main.tsx (ds-*.js): 0.25 to 0.28',
    'app_css_kb          4.500, was 4.500: the same',
  ]);
  // Past the first 15, a count; --all lists them.
  const many = structuredClone(AFTER);
  for (let i = 0; i < 20; i++) many.parts.app_js_kb.modules.push({ id: `app/src/m${i}.ts`, alone: 100 + i, saves: 1, chunk: 'ds-CCCCCCCC.js' });
  const short = changeLines(changes(BEFORE, many, BOTH), { name: 'x' });
  assert.equal(short.filter((l) => /app\/src\/m\d+\.ts/.test(l)).length, 13, 'the 15 largest: the new module, the one gone, and 13 of these');
  assert.ok(short.includes('    … and 8 more (--all)'), short.join('\n'));
  assert.equal(changeLines(changes(BEFORE, many, BOTH), { name: 'x', all: true }).filter((l) => /app\/src\/m\d+\.ts/.test(l)).length, 20);
  // A size that stayed while its modules didn't says so; a size missing is an error.
  const same = structuredClone(AFTER);
  same.sizes.app_js_kb = 100;
  assert.equal(changeLines(changes(BEFORE, same, BOTH), { name: 'x' })[1], 'app_js_kb         100.000, was 100.000: the same size');
  assert.throws(() => changeLines(changes({ sizes: {}, parts: {} }, AFTER, BOTH), { name: 'x' }), /printed no app_js_kb/);
});

test('the words: --all, --json, --against REV; any other is refused with the usage', () => {
  assert.deepEqual(options([]), { all: false, json: false });
  assert.deepEqual(options(['--json', '--all']), { all: true, json: true });
  assert.deepEqual(options(['--against', 'origin/main']), { all: false, json: false, against: 'origin/main' });
  assert.deepEqual(options(['--against=HEAD~2', '--all']), { all: true, json: false, against: 'HEAD~2' });
  for (const [words, why] of [[['--against'], /--against needs a revision/], [['--against', '--all'], /--against needs a revision/], [['--agianst', 'main'], /^--agianst\?\nusage: /], [['main'], /^main\?/]]) {
    assert.throws(() => options(words), (e) => e.usage === true && why.test(e.message), words.join(' '));
  }
});
