// The chunks' exports named as their own bindings, and given by position (export-names.ts).

import assert from 'node:assert/strict';
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';

import type { Plugin } from 'vite';

import { type BuiltFile, type ChunkCode, localExportNames, renamedByContent, withExportsByPosition, withLocalExportNames } from './export-names.ts';

function chunk(fileName: string, code: string, imports: string[] = [], dynamicImports: string[] = []): ChunkCode {
  const exports = [...(/export\{([^}]*)\}/.exec(code)?.[1] ?? '').matchAll(/(?:\w+ as )?([\w$]+)(?:,|$)/g)].map((m) => m[1]!);
  return { fileName, code, exports, imports, dynamicImports };
}

/** Runs `chunks` as ES modules, each in its own scope, the imports resolved by file name, and
 * returns the entry's `out`. */
async function run(chunks: readonly ChunkCode[], entry: string): Promise<unknown> {
  const urls = new Map<string, string>();
  const order = [...chunks].sort((a, b) => a.imports.length - b.imports.length);
  for (const c of order) {
    const code = c.code.replace(/from"\.\/([^"]+)"/g, (_, f: string) => `from"${urls.get(`assets/${f}`)}"`);
    urls.set(c.fileName, `data:text/javascript;base64,${Buffer.from(code).toString('base64')}`);
  }
  return ((await import(urls.get(entry)!)) as { out: unknown }).out;
}

test('an export is named as its binding, in its chunk and in each chunk that imports it', async () => {
  const ds = chunk('assets/ds-1.js', 'let gs=1,zn=s=>s+`…`;function q(){return 3}export{gs as $,zn as $n,q as A};');
  const views = chunk('assets/views-2.js', 'import{$ as e,$n as t}from"./ds-1.js";export const out=t(`a`)+e;', ['assets/ds-1.js']);
  const person = chunk('assets/person-3.js', 'import{A as A,$ as gs}from"./ds-1.js";export const out=A()+gs;', ['assets/ds-1.js']);
  const before = [await run([ds, views, person], 'assets/views-2.js'), await run([ds, views, person], 'assets/person-3.js')];
  assert.equal(withLocalExportNames([ds, views, person]), 3);
  assert.equal(ds.code, 'let gs=1,zn=s=>s+`…`;function q(){return 3}export{gs,zn,q};');
  assert.deepEqual(ds.exports, ['gs', 'zn', 'q']);
  assert.equal(views.code, 'import{gs as e,zn as t}from"./ds-1.js";export const out=t(`a`)+e;');
  assert.equal(person.code, 'import{q as A,gs}from"./ds-1.js";export const out=A()+gs;');
  assert.deepEqual([await run([ds, views, person], 'assets/views-2.js'), await run([ds, views, person], 'assets/person-3.js')], before);
});

test("a chunk loaded with import() keeps its names: they are read as its module's properties", () => {
  const views = chunk('assets/views-2.js', 'let x=1;export{x as v};');
  const ds = chunk('assets/ds-1.js', 'const m=()=>import("./views-2.js").then(m=>m.v);export{m as M};', [], ['assets/views-2.js']);
  assert.equal(withLocalExportNames([views, ds]), 1);
  assert.equal(views.code, 'let x=1;export{x as v};');
  assert.equal(ds.code, 'const m=()=>import("./views-2.js").then(m=>m.v);export{m};');
});

test('a chunk whose exports or imports are more than a list of names is left whole', () => {
  const cases: Array<[ChunkCode, ChunkCode]> = [
    [chunk('assets/a-1.js', 'let a=1;export{a as b,a as c};'), chunk('assets/u-1.js', 'import{b as x}from"./a-1.js";', ['assets/a-1.js'])],
    [chunk('assets/a-2.js', 'let a=1;export{a as default};'), chunk('assets/u-2.js', 'import x from"./a-2.js";', ['assets/a-2.js'])],
    [chunk('assets/a-3.js', 'let a=1;export{a as b};'), chunk('assets/u-3.js', 'import*as x from"./a-3.js";', ['assets/a-3.js'])],
    [chunk('assets/a-4.js', 'let a=1;export{a as b};'), chunk('assets/u-4.js', 'export{b}from"./a-4.js";', ['assets/a-4.js'])],
    [chunk('assets/a-5.js', 'let a=1;export{a as b};export*from"./z.js";'), chunk('assets/u-5.js', 'import{b}from"./a-5.js";', ['assets/a-5.js'])],
    // An import of it by a path other than the bundler's own (`./a-6.js`): its names couldn't follow.
    [chunk('assets/a-6.js', 'let a=1;export{a as b};'), chunk('assets/u-6.js', 'import{b as x}from"/app/assets/a-6.js";', ['assets/a-6.js'])],
  ];
  for (const [a, u] of cases) {
    const [ac, uc] = [a.code, u.code];
    assert.equal(withLocalExportNames([a, u]), 0, ac);
    assert.equal(a.code, ac);
    assert.equal(u.code, uc);
  }
});

test('code that does not parse fails, naming its chunk', () => {
  assert.throws(() => withLocalExportNames([chunk('assets/bad-1.js', 'let a=;export{a as b};')]), /assets\/bad-1\.js: .*export-names\.ts/);
});

function built(fileName: string, text: string | null, hashed = text !== null && fileName.endsWith('.js')): BuiltFile {
  return { fileName, text, hashed };
}

test('a chunk the renaming changed is named anew, and so is each chunk and page that names it', () => {
  const files = [
    built('assets/lists-AAAAAAAA.js', 'let a=1;export{a};'),
    built('assets/ds-BBBBBBBB.js', 'import{a as e}from"./lists-AAAAAAAA.js";const m=()=>import("./views-CCCCCCCC.js");export{m};'),
    built('assets/views-CCCCCCCC.js', 'import{m}from"./ds-BBBBBBBB.js";'),
    built('assets/alone-DDDDDDDD.js', 'export const x=1;'),
    built('index.html', '<script src="/app/assets/lists-AAAAAAAA.js"></script><script src="/app/assets/ds-BBBBBBBB.js"></script>'),
    built('assets/ds-EEEEEEEE.css', 'a{}'),
    built('assets/icon-FFFFFFFF.svg', null),
  ];
  const renames = renamedByContent(files, new Set(['assets/lists-AAAAAAAA.js']));
  // ds names lists; views names ds; alone names none of them.
  assert.deepEqual([...renames.keys()].sort(), ['assets/ds-BBBBBBBB.js', 'assets/lists-AAAAAAAA.js', 'assets/views-CCCCCCCC.js']);
  for (const [from, to] of renames) assert.match(to, new RegExp(`^${from.slice(0, -'AAAAAAAA.js'.length)}[A-Za-z0-9_-]{8}\\.js$`));
  assert.equal(new Set(renames.values()).size, 3);
  const [lists, ds, views] = ['assets/lists-AAAAAAAA.js', 'assets/ds-BBBBBBBB.js', 'assets/views-CCCCCCCC.js'].map((n) => renames.get(n)!.slice('assets/'.length));
  assert.deepEqual(
    files.map((f) => [f.fileName, f.text]),
    [
      [`assets/${lists}`, 'let a=1;export{a};'],
      [`assets/${ds}`, `import{a as e}from"./${lists}";const m=()=>import("./${views}");export{m};`],
      [`assets/${views}`, `import{m}from"./${ds}";`],
      ['assets/alone-DDDDDDDD.js', 'export const x=1;'],
      ['index.html', `<script src="/app/assets/${lists}"></script><script src="/app/assets/${ds}"></script>`],
      ['assets/ds-EEEEEEEE.css', 'a{}'],
      ['assets/icon-FFFFFFFF.svg', null],
    ],
  );
});

test("a chunk's exports go to its importers by position: those both take first, then the fewer taken alone", async () => {
  const ds = chunk('assets/ds-1.js', 'const gs=1,zn=s=>s+`!`,pv=2,vw=3;function q(){return 4}export{gs,zn,q,pv,vw};');
  // The person's views take four, one of them alone; the admin's three, one alone.
  const person = chunk('assets/person-2.js', 'import{gs as e,zn as t,q as n,pv as r}from"./ds-1.js";export const out=[e,t(`a`),n(),r];', ['assets/ds-1.js']);
  const views = chunk('assets/views-3.js', 'import{zn as e,gs as t,vw as n}from"./ds-1.js";export const out=[e(`b`),t,n];', ['assets/ds-1.js']);
  const all = [ds, person, views];
  const before = [await run(all, 'assets/person-2.js'), await run(all, 'assets/views-3.js')];
  assert.deepEqual(withExportsByPosition(all), ['assets/ds-1.js', 'assets/person-2.js', 'assets/views-3.js']);
  assert.equal(ds.code, 'const gs=1,zn=s=>s+`!`,pv=2,vw=3;function q(){return 4}export const $a=[gs,zn,vw,q,pv];');
  assert.deepEqual(ds.exports, ['$a']);
  assert.equal(person.code, 'import{$a}from"./ds-1.js";const[e,t,,n,r]=$a;export const out=[e,t(`a`),n(),r];');
  assert.equal(views.code, 'import{$a}from"./ds-1.js";const[t,e,n]=$a;export const out=[e(`b`),t,n];');
  assert.deepEqual([await run(all, 'assets/person-2.js'), await run(all, 'assets/views-3.js')], before);
});

test('a binding that is assigned stays an export by name, and the names of the lists are no names of the chunks', async () => {
  // `n` counts up as `more` is called: a list would hold what it was when the chunk had run.
  const ds = chunk('assets/ds-1.js', 'let n=0,$a=7;const more=()=>++n,six=6,ten=10,two=2;export{n,more,six,ten,two,$a};');
  const view = chunk('assets/view-2.js', 'import{n as e,more as t,six as r,ten as i,two as a,$a as o}from"./ds-1.js";const $b=[e,t(),e,r+i+a+o];export{$b as out};', ['assets/ds-1.js']);
  const before = await run([ds, view], 'assets/view-2.js');
  assert.deepEqual(before, [0, 1, 1, 25]);
  assert.deepEqual(withExportsByPosition([ds, view]), ['assets/ds-1.js', 'assets/view-2.js']);
  assert.equal(ds.code, 'let n=0,$a=7;const more=()=>++n,six=6,ten=10,two=2;export{n};export const $b=[more,six,ten,two,$a];');
  assert.deepEqual(ds.exports, ['n', '$b']);
  assert.equal(view.code, 'import{$b as $c,n as e}from"./ds-1.js";const[t,r,i,a,o]=$c;const $b=[e,t(),e,r+i+a+o];export{$b as out};');
  assert.deepEqual(await run([ds, view], 'assets/view-2.js'), before);
});

test('a chunk is left as it was when an importer would be no shorter, loads it in a cycle, or reads it as a module', () => {
  const left = (chunks: ChunkCode[]) => {
    const before = chunks.map((c) => c.code);
    assert.deepEqual(withExportsByPosition(chunks), []);
    assert.deepEqual(chunks.map((c) => c.code), before);
  };
  const ds = () => chunk('assets/ds-1.js', 'const a=1,b=2,c=3,d=4;export{a,b,c,d};');
  const all = () => chunk('assets/all-2.js', 'import{a as e,b as t,c as n,d as r}from"./ds-1.js";export const out=e+t+n+r;', ['assets/ds-1.js']);
  // The iframe page takes one of four: `import{$a}…;const[,,,e]=$a;` is longer than its import.
  left([ds(), all(), chunk('assets/frame-3.js', 'import{d as e}from"./ds-1.js";export const out=e;', ['assets/ds-1.js'])]);
  // The exporter imports its importer (through another chunk): the importer may run first.
  const cyclic = chunk('assets/ds-1.js', 'import"./mid-4.js";const a=1,b=2,c=3,d=4;export{a,b,c,d};', ['assets/mid-4.js']);
  left([cyclic, all(), chunk('assets/mid-4.js', 'import"./all-2.js";', ['assets/all-2.js'])]);
  // Loaded with import(), its exports are its module's properties.
  left([ds(), all(), chunk('assets/shell-5.js', 'import("./ds-1.js").then(m=>m.a);', [], ['assets/ds-1.js'])]);
  // More than a list of names.
  left([chunk('assets/ds-1.js', 'const a=1,b=2,c=3,d=4;export{a,b,c,d};export*from"./z.js";'), all()]);
  left([ds(), chunk('assets/all-2.js', 'import*as m from"./ds-1.js";export const out=m.a+m.b+m.c+m.d;', ['assets/ds-1.js'])]);
  // Every binding assigned somewhere: nothing to list.
  left([chunk('assets/ds-1.js', 'let a=1,b=2,c=3,d=4;a=b=c=d=0;export{a,b,c,d};'), all()]);
});

test('two builds name a chunk alike only when its bytes are alike', () => {
  // The bundler named both builds' chunks alike (their code before the renaming was), and the
  // renaming made one of them differently (another rule, another chunk loaded with import()).
  const once = (lists: string) => {
    const files = [built('assets/lists-AAAAAAAA.js', lists), built('assets/ds-BBBBBBBB.js', 'import{a}from"./lists-AAAAAAAA.js";')];
    renamedByContent(files, new Set(['assets/lists-AAAAAAAA.js']));
    return new Map(files.map((f) => [f.fileName, f.text]));
  };
  const [a, b, c] = [once('let a=1;export{a};'), once('let a=1;export{a as a};'), once('let a=1;export{a};')];
  assert.deepEqual([...a], [...c]);
  for (const [name, text] of b) assert.ok(!a.has(name) || a.get(name) === text, `${name} stands for two contents`);
  assert.equal([...b.keys()].filter((n) => a.has(n)).length, 0);
  // Nothing changed, nothing renamed.
  const files = [built('assets/lists-AAAAAAAA.js', 'export{a};')];
  assert.equal(renamedByContent(files, new Set()).size, 0);
  assert.equal(files[0]!.fileName, 'assets/lists-AAAAAAAA.js');
});

test('a chunk not named NAME-HASH.js fails the build, naming it', () => {
  assert.throws(() => renamedByContent([built('assets/lists.js', 'export{};')], new Set(['assets/lists.js'])), /assets\/lists\.js: not a chunk named NAME-HASH\.js/);
});

// The plugin in a build of Vite's own: a chunk the entry imports and a view loaded with import(),
// built with the renaming and without. A name both builds give is the same bytes in each (a browser
// that cached one build's file can't pair it with the other's), and the renamed build runs.
test("the plugin's build names no file as the build without it names other bytes, and runs", async () => {
  const { build } = await import('vite');
  const dir = mkdtempSync(path.join(tmpdir(), 'export-names-'));
  try {
    writeFileSync(path.join(dir, 'shared.js'), 'export const greet = (who) => `hello ${who}`;\nexport const answer = () => 42;\n');
    writeFileSync(path.join(dir, 'view.js'), "import { greet } from './shared.js';\nexport const view = () => greet('view');\n");
    writeFileSync(path.join(dir, 'main.js'), "import { answer, greet } from './shared.js';\nglobalThis.out = { main: greet('main') + answer(), lazy: () => import('./view.js').then((m) => m.view()) };\n");
    const once = async (plugins: Plugin[], outDir: string) => {
      await build({
        root: dir,
        configFile: false,
        logLevel: 'silent',
        plugins,
        build: { outDir, emptyOutDir: true, modulePreload: false, minify: true, rolldownOptions: { input: { main: path.join(dir, 'main.js') } } },
      });
      const files = new Map<string, string>();
      for (const f of readdirSync(path.join(outDir, 'assets'))) files.set(f, readFileSync(path.join(outDir, 'assets', f), 'utf8'));
      return files;
    };
    const plain = await once([], path.join(dir, 'plain'));
    const renamed = await once([localExportNames()], path.join(dir, 'renamed'));
    // The entry's chunk carries shared.js, and exports greet to the view's.
    assert.deepEqual([...plain.keys()].map((n) => n.split('-')[0]).sort(), ['main', 'view']);
    assert.deepEqual([...renamed.keys()].map((n) => n.split('-')[0]).sort(), ['main', 'view']);
    const main = [...renamed.keys()].find((n) => n.startsWith('main-'))!;
    assert.match(renamed.get(main)!, /export\{[\w$]+\};?\s*$/, "the entry's export is named as its binding");
    for (const [name, code] of renamed) assert.ok(!plain.has(name) || plain.get(name) === code, `${name} stands for two contents`);
    await import(pathToFileURL(path.join(dir, 'renamed', 'assets', main)).href);
    const out = (globalThis as unknown as { out: { main: string; lazy: () => Promise<string> } }).out;
    assert.equal(out.main, 'hello main42');
    assert.equal(await out.lazy(), 'hello view');
    // A second page that takes four of a shared chunk's exports gets them by position, and runs.
    writeFileSync(path.join(dir, 'lib.js'), 'export const one = () => 1;\nexport const two = () => 2;\nexport const three = () => 3;\nexport const four = () => 4;\n');
    writeFileSync(path.join(dir, 'a.js'), "import { one, two, three, four } from './lib.js';\nglobalThis.sums = [...(globalThis.sums ?? []), one() + two() + three() + four()];\n");
    writeFileSync(path.join(dir, 'b.js'), "import { four, three, two, one } from './lib.js';\nglobalThis.sums = [...(globalThis.sums ?? []), one() * two() * three() * four()];\n");
    const pages = async (plugins: Plugin[], outDir: string) => {
      await build({
        root: dir,
        configFile: false,
        logLevel: 'silent',
        plugins,
        build: { outDir, emptyOutDir: true, modulePreload: false, minify: true, rolldownOptions: { input: { a: path.join(dir, 'a.js'), b: path.join(dir, 'b.js') } } },
      });
      return new Map(readdirSync(path.join(outDir, 'assets')).map((f) => [f, readFileSync(path.join(outDir, 'assets', f), 'utf8')] as const));
    };
    const [named, listed] = [await pages([], path.join(dir, 'named')), await pages([localExportNames()], path.join(dir, 'listed'))];
    const of = (files: Map<string, string>, page: string) => [...files].find(([n]) => n.startsWith(`${page}-`))!;
    assert.match(of(listed, 'a')[1], /^import\{[\w$]+\}from"\.\/[^"]+";const\[[\w$,]+\]=/, 'the page takes the list apart');
    for (const [name, code] of listed) assert.ok(!named.has(name) || named.get(name) === code, `${name} stands for two contents`);
    await import(pathToFileURL(path.join(dir, 'listed', 'assets', of(listed, 'a')[0])).href);
    await import(pathToFileURL(path.join(dir, 'listed', 'assets', of(listed, 'b')[0])).href);
    assert.deepEqual((globalThis as unknown as { sums: number[] }).sums, [10, 24]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
