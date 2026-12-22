// A table of constants' members written as their values (const-tables.ts), and the constants the
// packages' builds write where they are read (build-package.mjs).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { minifySync } from 'rolldown/utils';

import { bundle } from './build-package.mjs';
import { withTablesInlined } from './const-tables.ts';

const TABLE = 'const T = { a: 1, b: "two", "c-d": 3, neg: -4, on: true };\n';

/** `code` after the step, which must have written out exactly `tables`. */
function inlined(code: string, tables: string[] = ['T']): string {
  const out = withTablesInlined(code);
  assert.deepEqual(out.tables, tables, code);
  return out.code;
}

/** What `code` leaves in `out` when run. */
function run(code: string): unknown {
  return (new Function(`${code}\nreturn out;`) as () => unknown)();
}

test("each read of a table's member is its value, the code runs the same, and the minifier leaves the table out", () => {
  const code = `${TABLE}const f = (x) => x - T.neg + T.a;\nconst out = [T.a, T.b, T.on, f(1), T.a.toFixed(1), T?.b, { a: T.a }.a, 5 - T.neg];`;
  const out = inlined(code);
  assert.equal(out, `${TABLE}const f = (x) => x - (-4) + (1);\nconst out = [(1), ("two"), (true), f(1), (1).toFixed(1), ("two"), { a: (1) }.a, 5 - (-4)];`);
  assert.deepEqual(run(out), run(code));
  const min = minifySync('chunk.mjs', `${out}\nexport { out };`, { module: true }).code;
  assert.doesNotMatch(min, /neg|c-d|on:/, 'the table is gone');
});

test('a read where something is written through an index or a default is still a read', () => {
  const code = `${TABLE}const list = [0, 0], out = {};\nlist[T.a] = 7;\n[out.x = T.b] = [];\nout.list = list;\nfor (out[T.b] of [5]);`;
  const out = inlined(code);
  assert.match(out, /list\[\(1\)\] = 7;\n\[out\.x = \("two"\)\] = \[\];/);
  assert.match(out, /for \(out\[\("two"\)\] of \[5\]\);/);
  assert.deepEqual(run(out), run(code));
});

test("a member's name elsewhere isn't a read: a property, a method, a label", () => {
  const code = `${TABLE}const o = { T: 1, a: T.a };\nclass C { T() { return o.T; } }\nT: for (;;) break T;\nconst out = [o.a, new C().T()];`;
  const out = inlined(code);
  assert.match(out, /const o = \{ T: 1, a: \(1\) \};\nclass C \{ T\(\) \{ return o\.T; \} \}\nT: for \(;;\) break T;/);
  assert.deepEqual(run(out), run(code));
});

test('a table used any other way keeps its reads, every one', () => {
  const kept = [
    // handed on, or read whole
    'f(T); const out = T.a;',
    'const out = [Object.keys(T), T.a];',
    'const out = { T }, x = T.a;',
    'const out = T.a; export { T };',
    'const out = T.a; export { T as U };',
    // read by index, or of a member it doesn't have
    'const k = "a", out = [T[k], T.a];',
    'const out = [T["a"], T.a];',
    'const out = [T.toString(), T.a];',
    'const out = [T.missing, T.a];',
    // written
    'T.a = 2; const out = T.a;',
    'T.a += 2; const out = T.a;',
    'T.a++; const out = T.a;',
    'delete T.a; const out = T.a;',
    '[T.a] = [2]; const out = T.a;',
    '({ x: T.a } = { x: 2 }); const out = T.a;',
    '[...T.b] = [2]; const out = T.a;',
    'for (T.a of [2]); const out = T.a;',
    'for (T.a in { x: 1 }); const out = T.a;',
    // a chunk that calls eval could write one from a string
    'eval("T.a = 2"); const out = T.a;',
    'const out = [T.a, (0, eval)("1")];',
    // the name bound a second time: a read could be of the other
    'const f = (T) => T.a, out = f({ a: 2 }) + T.a;',
    'function g() { const T = { a: 2 }; return T.a; } const out = g() + T.a;',
    'function g() { try { throw { a: 2 }; } catch (T) { return T.a; } } const out = g() + T.a;',
    'const g = function T() { return T.a; }, out = [g, T.a];',
    'const out = class T { static a = T.a; };',
  ];
  for (const rest of kept) {
    const code = TABLE + rest;
    assert.deepEqual(withTablesInlined(code), { code, tables: [] }, rest);
  }
  // Declared twice at the top: neither is the one a read names.
  const twice = `var T = { a: 1 };\nvar T = { a: 2 };\nconst out = T.a;`;
  assert.deepEqual(withTablesInlined(twice), { code: twice, tables: [] });
});

test("what isn't a table of constants is left alone, and so is one nothing reads", () => {
  for (const code of [
    'const T = { a: 1, b: f() }; const out = T.a;',
    'const T = { a: 1, b: [2] }; const out = T.a;',
    'const T = { a: 1, ...U }; const out = T.a;',
    'const T = { a: 1, [k]: 2 }; const out = T.a;',
    'const T = { a: 1, get b() { return 2; } }; const out = T.a;',
    'const T = { a: 1, b() {} }; const out = T.a;',
    'const T = { a: 1, __proto__: 2 }; const out = T.a;',
    'const T = { a: 1, b: /x/ }; const out = T.a;',
    'const T = { a: 1, b: null }; const out = T.a;',
    'const T = {}; const out = T.a;',
    'const [T] = [{ a: 1 }]; const out = T.a;',
    // Not at the top level: a function's own.
    'function g() { const T = { a: 1 }; return T.a; } const out = g();',
    TABLE,
  ]) {
    assert.deepEqual(withTablesInlined(code), { code, tables: [] }, code);
  }
  assert.throws(() => withTablesInlined('const T = {', 'broken.js'), /broken\.js doesn't parse: .*\(web\/scripts\/const-tables\.ts\)/);
});

test('each table is judged alone: one kept whole beside one written out', () => {
  const code = 'const A = { x: 1 }, B = { y: 2 };\nconst out = [A.x, B.y, Object.keys(B)];';
  assert.equal(inlined(code, ['A']), 'const A = { x: 1 }, B = { y: 2 };\nconst out = [(1), B.y, Object.keys(B)];');
});

/** The package's entry `entry`, built as its dist file is and not written. */
async function built(entry: string, exports: boolean): Promise<string> {
  const result = (await bundle('client', entry, 'out.js', { exports }, { write: false })) as unknown as { output: Array<{ type: string; code?: string }> };
  const chunks = result.output.filter((o) => o.type === 'chunk');
  assert.equal(chunks.length, 1);
  return chunks[0]!.code!;
}

test("the client's build writes a module's own constants where they are read", async () => {
  // net/ring.ts: CONTROL_BYTES (16) and RECORD_HEADER (8), each read in several places and
  // declared at the module's top level.
  const code = await built('net/ring.ts', true);
  assert.match(code, /new SharedArrayBuffer\(16\+/);
  assert.match(code, /new ArrayBuffer\(8\)/);
  assert.doesNotMatch(code, /\b(const|let|var) \w+=(16|8)[,;]/);
});

test("the client's build writes the protocol's message types as their numbers", async () => {
  // The display worker decodes by swp/display.ts's DisplayMsgType, a table of 14.
  const code = await built('display/worker.ts', false);
  assert.doesNotMatch(code, /\b(Epoch|CreateSurface|SurfaceToCache|EvictCache):/);
  assert.match(code, /case 11:/);
});
