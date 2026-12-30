// The packages' builds (ghostty-wasm.ts): ghostty-web's module as it is bundled.

import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';

import {
  alternation,
  asBundled,
  ENCODER_METHODS,
  LOADER_LEFT_OUT,
  OUT_OF_TURN,
  SHORT_PROPERTIES,
  LEFT_OUT_METHODS,
  OPTIONS_LEFT_OUT,
  WASM_CONFIG_LEFT_OUT,
  UNUSED_METHODS,
  UNUSED_PAIRS,
  withEnumReadsInlined,
  withoutEmbeddedWasm,
  withoutEnumNames,
  withoutKeyEncoding,
  withoutLeftOutWords,
  withoutLoader,
  withoutMethods,
  withoutOptionChanges,
  withoutStubImport,
  withoutWasmConfig,
  withShortProperties,
} from './ghostty-wasm.ts';
import { bundle, ENTRIES } from './build-package.mjs';

test("ghostty-web's module loses its import of the fs/promises stub, and the call still throws into its catch", async () => {
  const code = 'try{const I=await (await import("./__vite-browser-external-2447137e.js")).readFile(A);B=I.buffer}catch{}';
  const out = withoutStubImport(code);
  assert.equal(out, 'try{const I=await ({}).readFile(A);B=I.buffer}catch{}');
  // As in a browser, where the stub's module has no readFile: the path is fetched instead.
  const run = new Function('A', `return (async () => { let B = 'fetched'; ${out}; return B; })()`) as (a: string) => Promise<string>;
  assert.equal(await run('x.wasm'), 'fetched');
  assert.throws(() => withoutStubImport('const x = 1;'), /holds 0 dynamic imports of its fs\/promises stub, not 1/);
  assert.throws(() => withoutStubImport(code + code), /holds 2 dynamic imports/);
});

const GHOSTTY = path.join(import.meta.dirname, '..', 'node_modules', 'ghostty-web', 'dist', 'ghostty-web.js');

test("the installed ghostty-web has one of each, and is bundled with no dynamic import", () => {
  const out = asBundled(readFileSync(GHOSTTY, 'utf8'));
  assert.equal(/\bimport\s*\(/.test(out), false);
  assert.equal(/data:application\/wasm;base64,[A-Za-z0-9+/=]{64}/.test(out), false);
  // No loader, no read of an enum's member by name (the module's own; the object is left out
  // unused when it is bundled), none of the methods.
  assert.equal(/\bloadFromPath\b|\bstatic async load\(|\bo\.KP_ENTER\b/.test(out), false);
  const codes = /^const [\w$]+ = \/(\^\(\?:Key\[A-Z\]\|.*\$)\/;$/m.exec(out)?.[1];
  assert.ok(codes !== undefined && new RegExp(codes).test('Backquote') && !new RegExp(codes).test('ShiftLeft'), 'the map of key codes, as a pattern of the codes');
  for (const name of [...UNUSED_METHODS, ...UNUSED_PAIRS]) assert.equal(new RegExp(`^\\s*(?:(?:get|set|static|async) )*${name}\\(`, 'm').test(out), false, name);
});

test("ghostty-web's enums become objects of their members, with no names by value, and run the same", () => {
  const code = 'var H = /* @__PURE__ */ ((Q) => (Q[Q.A_B = 0] = "A_B", Q[Q.C = 4] = "C", Q))(H || {}), x = 1;\nconst f = () => H.C + x;';
  const { code: out, enums } = withoutEnumNames(code);
  assert.equal(enums, 1);
  assert.equal(out, 'var H = { A_B: 0, C: 4 }, x = 1;\nconst f = () => H.C + x;');
  const run = (c: string) => new Function(`${c}; return [H.A_B, H.C, f()];`)() as number[];
  assert.deepEqual(run(out), run(code));
  // Read by index, the names would be needed: refused.
  assert.throws(() => withoutEnumNames(code + '\nH[n];'), /reads its enum H by index/);
  assert.throws(() => withoutEnumNames('const x = 1;'), /holds no enum/);
  // A member whose name by value isn't its own: refused.
  assert.throws(() => withoutEnumNames(code.replace('= "C"', '= "D"')), /maps 4 back to D, not C/);
  // One member written some other way leaves a `Q[Q.` this can't read: refused.
  assert.throws(() => withoutEnumNames(code.replace('Q[Q.C = 4]', 'Q[Q.C = -4]')), /holds no enum|an enum this can't read/);
});

test("the installed ghostty-web's six enums lose their names by value", () => {
  const { code, enums } = withoutEnumNames(readFileSync(GHOSTTY, 'utf8'));
  assert.equal(enums, 6);
  assert.equal(code.includes('Q[Q.'), false);
  assert.ok(code.includes('e = { BOLD: 1, ITALIC: 2,'), 'CellFlags');
});

test("an enum's reads in the module become its numbers, the same when run, and what can't be told is refused", () => {
  const code = 'var H = { A_B: 0, C: 4 }, x = 1;\nconst f = (y) => H.C + x + y.C, g = () => H.A_B.toString(), h = () => H;';
  const members = new Map([['H', new Map([['A_B', 0], ['C', 4]])]]);
  const { code: out, reads } = withEnumReadsInlined(code, members);
  assert.equal(reads, 2);
  assert.equal(out, 'var H = { A_B: 0, C: 4 }, x = 1;\nconst f = (y) => 4 + x + y.C, g = () => (0).toString(), h = () => H;');
  const run = (c: string) => new Function(`${c}; return [f({ C: 1 }), g(), h().C];`)() as unknown[];
  assert.deepEqual(run(out), run(code));
  // The name bound again (a parameter): a read may be of that one.
  assert.throws(() => withEnumReadsInlined(code + '\nfunction k(H) { return H.C; }', members), /binds its enum's name H 2 times/);
  assert.throws(() => withEnumReadsInlined(code + '\nH.D;', members), /reads H.D, which its enum doesn't have/);
  assert.throws(() => withEnumReadsInlined(code + '\nH.C = 5;', members), /writes H.C/);
  assert.throws(() => withEnumReadsInlined(code + '\nH.C++;', members), /writes H.C/);
});

test("ghostty-web's loader goes, and init() and getGhostty() say why", async () => {
  const code = [
    'class q {',
    '  constructor(A) { this.exports = A; }',
    '  static async load(A) { return q.loadFromPath(A ?? "x.wasm"); }',
    '  static async loadFromPath(A) { return new q(await fetch(A)); }',
    '}',
    'let R = null;',
    'async function oA() { R || (R = await q.load()); }',
    'function CA() { if (!R) throw new Error("not initialized"); return R; }',
    'export { q as Ghostty, CA as getGhostty, oA as init };',
  ].join('\n');
  const out = withoutLoader(code);
  assert.equal(/\bload(FromPath)?\b/.test(out), false);
  const [Ghostty, getGhostty, init] = new Function(`${out.replace(/export \{[^}]*\};/, '')}; return [q, CA, oA];`)() as [
    new (a: number) => { exports: number },
    () => unknown,
    () => Promise<unknown>,
  ];
  assert.equal(new Ghostty(7).exports, 7);
  assert.throws(getGhostty, (e: Error) => e.message === LOADER_LEFT_OUT);
  await assert.rejects(init, (e: Error) => e.message === LOADER_LEFT_OUT);
  // A module that reads its loader elsewhere, or doesn't have it as this reads it: refused.
  assert.throws(() => withoutLoader(code + '\nconst again = () => q.load();'), /still reads Ghostty's load/);
  assert.throws(() => withoutLoader(code.replace('static async loadFromPath', 'static async fromPath')), /has 1 of the static load and loadFromPath, not 2/);
  assert.throws(() => withoutLoader(code.replace('CA as getGhostty, ', '')), /exports no getGhostty/);
});

test("the methods nothing calls go, and one written anywhere else in the code is refused", () => {
  const code = 'class A {\n  /** a.used() calls b, not unused() */\n  used() { return 1; }\n  unused() { return 2; }\n  get gone() { return 3; }\n}\nnew A().used();';
  const out = withoutMethods(code, ['unused', 'gone']);
  assert.equal(out.includes('return 2') || out.includes('return 3'), false);
  assert.equal(new Function(`${out}; return new A().used();`)(), 1);
  assert.throws(() => withoutMethods(code, ['used']), /names used 2 times: something may call it/);
  assert.throws(() => withoutMethods(code, ['nothing']), /defines 0 methods named nothing, not 1/);
  assert.throws(() => withoutMethods(code + '\nclass B { unused() {} }', ['unused']), /defines 2 methods named unused/);
  // Two of one name, one calling the other: both go, unless something else names them.
  const pair = 'class M { all() { return 4; } }\nclass T { all() { return new M().all(); } keep() { return 5; } }';
  const alone = withoutMethods(pair, ['all'], 2);
  assert.equal(alone.includes('all'), false);
  assert.equal(new Function(`${alone}; return new T().keep();`)(), 5);
  assert.throws(() => withoutMethods(pair + '\nnew T().all();', ['all'], 2), /names all 4 times: something may call it/);
  assert.throws(() => withoutMethods(pair, ['keep'], 2), /defines 1 methods named keep, not 2/);
});

test("Salsa's own code reads none of the enums ghostty-web exports by index, which loses their names", () => {
  const module = readFileSync(GHOSTTY, 'utf8');
  const locals = new Set([...module.matchAll(/(?<![\w$])([A-Za-z_$][\w$]*) = \/\* @__PURE__ \*\/ \(\(Q\) =>/g)].map(([, name]) => name));
  const exported = [...module.slice(module.lastIndexOf('export {')).matchAll(/([\w$]+) as ([\w$]+)/g)]
    .filter(([, local]) => locals.has(local!))
    .map(([, , name]) => name!);
  assert.deepEqual(exported.sort(), ['CellFlags', 'KeyEncoderOption']);
  const byIndex = new RegExp(`(?<![\\w.$])(?:${exported.join('|')})\\[`);
  const sources = ['app/src', 'packages/client/src', 'packages/elements/src'].flatMap((dir) =>
    readdirSync(path.join(import.meta.dirname, '..', dir), { recursive: true, encoding: 'utf8' })
      .filter((name) => /\.tsx?$/.test(name))
      .map((name) => path.join(import.meta.dirname, '..', dir, name)),
  );
  assert.ok(sources.length > 50);
  for (const source of sources) assert.equal(byIndex.test(readFileSync(source, 'utf8')), false, source);
});

test("Salsa's own code and tests name none of the ghostty-web methods its builds leave out", () => {
  // The tests too: an end-to-end test reaches into the page's terminal (test-hook.ts, `scrollToTop`).
  const named = new RegExp(`(?<![\\w$])(?:${[...UNUSED_METHODS, ...UNUSED_PAIRS, ...ENCODER_METHODS, ...LEFT_OUT_METHODS].join('|')})(?![\\w$])`);
  const sources = ['app/src', 'packages/client/src', 'packages/elements/src', 'tests', 'examples'].flatMap((dir) =>
    readdirSync(path.join(import.meta.dirname, '..', dir), { recursive: true, encoding: 'utf8' })
      .filter((name) => /\.(tsx?|m?js)$/.test(name) && !name.split(path.sep).includes('node_modules') && !name.split(path.sep).includes('dist'))
      .map((name) => path.join(import.meta.dirname, '..', dir, name)),
  );
  assert.ok(sources.length > 100);
  for (const source of sources) assert.equal(named.exec(readFileSync(source, 'utf8'))?.[0], undefined, source);
});

/** ghostty-web's InputHandler from `code` (the module), run under Node. */
async function inputHandler(code: string): Promise<new (...args: unknown[]) => { handleKeyDown(e: unknown): void }> {
  const module = (await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`)) as { InputHandler: new (...args: unknown[]) => { handleKeyDown(e: unknown): void } };
  return module.InputHandler;
}

test("ghostty-web's InputHandler encodes no key, and does to each key's event what it did", async () => {
  const module = readFileSync(GHOSTTY, 'utf8');
  const out = asBundled(module);
  assert.equal(/\bcreateKeyEncoder\b|\bencoder\.encode\(/.test(out), false);
  const before = await inputHandler(module);
  const after = await inputHandler(out);
  const container = { hasAttribute: () => true, setAttribute: () => {}, style: {}, addEventListener: () => {} };
  // The encoder the original makes, for its bytes (which a terminal with disableStdin drops).
  const ghostty = { createKeyEncoder: () => ({ setOption: () => {}, encode: () => new Uint8Array([0x1b, 0x5b, 0x41]) }) };
  // Every code ghostty-web maps, and some it doesn't; each with each set of modifiers.
  const codes = [...module.matchAll(/^ {2}(\w+): o\.\w+,?$/gm)].map(([, c]) => c!);
  assert.ok(codes.length > 100 && codes.includes('KeyA') && codes.includes('F24'), 'the map of key codes, as this reads it');
  const keys: Record<string, string> = { KeyA: 'a', Digit1: '1', Space: ' ', Minus: '-', Enter: 'Enter', ArrowUp: 'ArrowUp' };
  for (const code of [...codes, 'MediaPlayPause', 'Fn', 'AudioVolumeUp', 'Lang1']) {
    for (let m = 0; m < 16; m++) {
      const seen = (handler: new (...args: unknown[]) => { handleKeyDown(e: unknown): void }, custom?: (e: unknown) => boolean) => {
        const did: string[] = [];
        const event = {
          code,
          key: keys[code] ?? code,
          shiftKey: (m & 1) !== 0,
          ctrlKey: (m & 2) !== 0,
          altKey: (m & 4) !== 0,
          metaKey: (m & 8) !== 0,
          isComposing: false,
          keyCode: 0,
          preventDefault: () => did.push('preventDefault'),
          stopPropagation: () => did.push('stopPropagation'),
        };
        new handler(ghostty, container, () => {}, () => {}, undefined, custom, () => false).handleKeyDown(event);
        return did.join(' ');
      };
      assert.equal(seen(after), seen(before), `${code} with modifiers ${m}`);
      // A live terminal's handler takes every key but the clipboard's shortcuts (terminal-session.ts).
      const live = (e: unknown) => !(e as { ctrlKey: boolean; code: string }).ctrlKey;
      assert.equal(seen(after, live), seen(before, live), `${code} with modifiers ${m}, in a live terminal`);
    }
  }
});

test("withoutKeyEncoding refuses a handler it can't read", () => {
  const module = withoutEnumNames(readFileSync(GHOSTTY, 'utf8')).code;
  assert.throws(() => withoutKeyEncoding(module.replace('P as InputHandler,', '')), /InputHandler is no class this can read/);
  assert.throws(() => withoutKeyEncoding(module.replace('this.encoder = A.createKeyEncoder(), ', '')), /makes 0 key encoders in its constructor/);
  assert.throws(() => withoutKeyEncoding(module.replace('this.encoder.encode({', 'this.encoder.encodeKey({')), /encodes a key in a way this can't read/);
  assert.throws(() => withoutKeyEncoding(module.replace('switch (B) {', 'switch (B) {\n        default: break;')), /writes its keys' bytes in a way this can't read/);
  assert.throws(() => withoutKeyEncoding(module.replace('dispose() {\n    this.isDisposed ||', 'dispose() {\n    this.encoder = 0, this.isDisposed ||')), /still names its encoder/);
});

test('every terminal Salsa makes takes no input of its own (disableStdin), so no key bytes are missed', () => {
  const dir = path.join(import.meta.dirname, '..', 'packages', 'client', 'src');
  const sources = readdirSync(dir, { recursive: true, encoding: 'utf8' })
    .filter((name) => /\.ts$/.test(name) && !name.endsWith('.test.ts'))
    .map((name) => readFileSync(path.join(dir, name), 'utf8'));
  const made = sources.flatMap((s) => [...s.matchAll(/new Terminal\(\{([^}]*)\}\)/g)].map(([, options]) => options!));
  assert.equal(sources.join('\n').match(/new Terminal\(/g)?.length, made.length, 'each Terminal made with its options written in place');
  assert.ok(made.length >= 2);
  for (const options of made) assert.match(options, /\bdisableStdin: true,/);
});

test('the short properties are written short everywhere they are read, written, defined or taken apart, and run the same', () => {
  const code = [
    'class A {',
    '  static LIMIT_MS = 5;',
    '  constructor(o) { this.longName = 1; this.other = o; this.$x = 0; }',
    '  get doubled() { return this.longName * 2; }',
    '  bump() { this.longName++; return this; }',
    '  read() { const { longName, other: o = 9 } = this; return [longName, o, A.LIMIT_MS, this?.longName]; }',
    '}',
    'class B extends A { bump() { super.bump(); return this.doubled; } }',
    'const b = new B(4); const longName = 7; const made = { longName, other: b.other, plain: "longish" };',
    'const run = () => [b.bump(), b.read(), made.longName, made.other, Object.keys(made).length];',
  ].join('\n');
  const names = ['longName', 'doubled', 'bump', 'LIMIT_MS'];
  const out = withShortProperties(code, names);
  for (const name of names) assert.equal(new RegExp(`\\.${name}\\b`).test(out), false, name);
  assert.match(out, /\{ \$0: longName, other: b\.other/);
  assert.match(out, /const \{ \$0: longName, other: o = 9 \} = this/);
  const result = (c: string) => new Function(`${c}; return run();`)() as unknown;
  assert.deepEqual(result(out), result(code));
  // Not a property the module defines, written in a string, or a short name it has already: refused.
  assert.throws(() => withShortProperties(code, ['plain']), /defines no property plain/);
  assert.throws(() => withShortProperties(code + '\nconst k = "other";', ['other']), /writes other in a string/);
  assert.throws(() => withShortProperties(code + '\nconst $1 = 0;', ['longName', 'other']), /has a name \$1 already/);
});

test("ghostty-web's short properties are its own: no name of the browser's or of JavaScript's, none Salsa writes anywhere", () => {
  const module = readFileSync(GHOSTTY, 'utf8');
  const out = asBundled(module);
  const bare = (c: string) => c.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, '');
  for (const name of SHORT_PROPERTIES) assert.equal(new RegExp(`(?<![\\w$])${name}(?![\\w$])`).test(bare(out)), false, `${name} is left in the module`);
  // TypeScript's lib: every name the browser and JavaScript give an object.
  const ts = path.join(import.meta.dirname, '..', 'node_modules', '@typescript');
  const libs = readdirSync(ts)
    .map((pkg) => path.join(ts, pkg, 'lib'))
    .filter((dir) => readdirSync(path.dirname(dir)).includes('lib'))
    .flatMap((dir) => readdirSync(dir).filter((f) => /^lib\..*\.d\.ts$/.test(f)).map((f) => path.join(dir, f)));
  assert.ok(libs.some((f) => f.endsWith('lib.dom.d.ts')), "TypeScript's lib.dom.d.ts");
  const words = (files: string[]) => new Set(files.flatMap((f) => readFileSync(f, 'utf8').match(/[A-Za-z_$][\w$]*/g) ?? []));
  const lib = words(libs);
  // Salsa's sources, tests, tools and checks: a terminal's internals are reached by name there.
  const root = path.join(import.meta.dirname, '..', '..');
  const salsa = words(
    ['web/app', 'web/packages/client/src', 'web/packages/elements/src', 'web/tests', 'web/examples', 'web/scripts', 'tools', 'checks'].flatMap((dir) =>
      readdirSync(path.join(root, dir), { recursive: true, encoding: 'utf8' })
        .filter((name) => /\.(tsx?|m?js|py|sh|html|json|md)$/.test(name) && !name.split(path.sep).some((p) => p === 'node_modules' || p === 'dist' || p === 'e2e-runs'))
        .map((name) => path.join(root, dir, name))
        // The list's own files.
        .filter((file) => !['ghostty-wasm.ts', 'build-package.test.ts'].includes(path.basename(file))),
    ),
  );
  for (const name of SHORT_PROPERTIES) {
    assert.equal(lib.has(name), false, `${name} is a name of TypeScript's lib`);
    assert.equal(salsa.has(name), false, `${name} is a word of Salsa's`);
  }
});

test('alternation matches each word whole and nothing else', () => {
  const words = ['F1', 'F2', 'F9', 'F10', 'F12', 'F24', 'KeyA', 'KeyB', 'KeyC', 'KeyZ', 'Digit0', 'Digit1', 'Enter', 'End', 'Escape', 'E', 'Numpad5', 'NumLock'];
  const re = new RegExp(`^${alternation(words)}$`);
  for (const w of words) assert.ok(re.test(w), w);
  // Each word changed by a character, shorter, longer, and others.
  const near = words.flatMap((w) => [w.slice(0, -1), `${w}0`, `${w}A`, `x${w}`, w.toLowerCase(), w.replace(/.$/, (c) => String.fromCharCode(c.charCodeAt(0) + 1))]);
  for (const w of [...near, 'F3', 'F11', 'F25', 'KeyD', 'Digit2', 'En', 'Numpad', '', 'Key[A-Z]'].filter((x) => !words.includes(x))) assert.equal(re.test(w), false, w);
  assert.equal(alternation(['KeyA', 'KeyB', 'KeyC', 'KeyD']), 'Key[A-D]');
  assert.throws(() => alternation(['Key.A']), /isn't of letters and digits/);
});

test("withoutKeyEncoding refuses a map of codes it can't read, or one read elsewhere", () => {
  const module = withoutEnumNames(readFileSync(GHOSTTY, 'utf8')).code;
  assert.throws(() => withoutKeyEncoding(module.replace('return u[A] ?? null;', 'return u[A] || null;')), /maps a key's code in a way this can't read/);
  assert.throws(() => withoutKeyEncoding(module.replace('const u = {', 'const u = {\n  ...extra,')), /no object of codes named u/);
  assert.throws(() => withoutKeyEncoding(`${module}\nconst codes = Object.keys(u);`), /has its map of codes u named 3 times/);
});

test("ghostty-web's Terminal builds no WASM config of its own, and says why", async () => {
  const module = readFileSync(GHOSTTY, 'utf8');
  const out = asBundled(module);
  assert.equal(/\bparseColorToHex\b/.test(out), false);
  const { Terminal } = (await import(`data:text/javascript;base64,${Buffer.from(out).toString('base64')}`)) as { Terminal: { prototype: { buildWasmConfig(): unknown } } };
  assert.throws(() => Terminal.prototype.buildWasmConfig.call({}), (e: Error) => e.message === WASM_CONFIG_LEFT_OUT);
  assert.throws(() => withoutWasmConfig(module.replace('buildWasmConfig() {', 'wasmConfig() {')), /Terminal has 0 methods buildWasmConfig, not 1/);
});

test('every terminal Salsa makes has its own WASM config before it opens, which is when ghostty-web first builds one', () => {
  const dir = path.join(import.meta.dirname, '..', 'packages', 'client', 'src');
  const sources = readdirSync(dir, { recursive: true, encoding: 'utf8' })
    .filter((name) => /\.ts$/.test(name) && !name.endsWith('.test.ts'))
    .map((name) => readFileSync(path.join(dir, name), 'utf8'));
  let made = 0;
  for (const source of sources) {
    for (const m of source.matchAll(/new Terminal\(/g)) {
      made++;
      const after = source.slice(m.index);
      const installed = after.search(/\binstallWasmConfig\(/);
      const opened = after.search(/\.open\(/);
      assert.ok(installed !== -1 && opened !== -1 && installed < opened, 'installWasmConfig before open()');
    }
  }
  assert.ok(made >= 2);
  // ghostty-web calls it from open() and reset(), never from its constructor.
  const module = readFileSync(GHOSTTY, 'utf8');
  const ctor = module.slice(module.indexOf('class IA {'), module.indexOf('\n  }\n', module.indexOf('class IA {')));
  assert.ok(ctor.includes('constructor(') && !ctor.includes('buildWasmConfig'), "the Terminal's constructor");
});

test("an open ghostty-web Terminal takes no option in Salsa's builds, and Salsa sets none", async () => {
  const module = readFileSync(GHOSTTY, 'utf8');
  const out = asBundled(module);
  for (const name of LEFT_OUT_METHODS) assert.equal(new RegExp(`\\b${name}\\b`).test(out), false, name);
  const { Terminal } = (await import(`data:text/javascript;base64,${Buffer.from(out).toString('base64')}`)) as { Terminal: new (o: object) => { options: Record<string, unknown>; isOpen: boolean } };
  const t = new Terminal({ ghostty: {}, cols: 80, rows: 24, disableStdin: true });
  t.options['fontSize'] = 16;
  assert.equal(t.options['fontSize'], 16, 'before open(), as it was');
  t.isOpen = true;
  assert.throws(() => (t.options['fontSize'] = 18), (e: Error) => e.message === OPTIONS_LEFT_OUT);
  assert.throws(() => withoutOptionChanges(module.replace('handleOptionChange(A, B, g) {', 'optionChanged(A, B, g) {')), /Terminal has 0 methods handleOptionChange, not 1/);
  // ghostty-web sets none of its own, and Salsa's code, tests, tools and checks set none.
  assert.equal(/\.options(\.\w+|\[[^\]]+\])\s*(=[^=]|\+=|-=)/.test(module), false);
  const root = path.join(import.meta.dirname, '..', '..');
  const files = ['web/app', 'web/packages/client/src', 'web/packages/elements/src', 'web/tests', 'web/examples', 'tools', 'checks'].flatMap((dir) =>
    readdirSync(path.join(root, dir), { recursive: true, encoding: 'utf8' })
      .filter((name) => /\.(tsx?|m?js|py|sh)$/.test(name) && !name.split(path.sep).some((p) => p === 'node_modules' || p === 'dist'))
      .map((name) => path.join(root, dir, name)),
  );
  assert.ok(files.length > 100);
  for (const file of files) assert.equal(/\.options(\.\w+|\[[^\]]+\])\s*(=[^=]|\+=|-=)/.test(readFileSync(file, 'utf8')), false, file);
});

/** The client's dist file `file`, built in memory as `just bundle-size` builds it. */
async function clientFile(file: string): Promise<string> {
  const [entry, , options] = ENTRIES.client.find(([, f]) => f === file)!;
  const result = (await bundle('client', entry, file, options, { write: false })) as unknown as { output: Array<{ type: string; code?: string }> };
  return result.output.filter((o) => o.type === 'chunk').map((o) => o.code!).join('\n');
}

test("the page's client carries no zstd decoder: the display worker, which has one for the display stream, reads a recording's checkpoints", async () => {
  // fzstd's own words for a broken frame: in the file that bundles it.
  const zstd = 'invalid zstd data';
  assert.ok((await clientFile('display-worker.js')).includes(zstd));
  assert.ok(!(await clientFile('salsa-client.js')).includes(zstd), 'salsa-client.js bundles fzstd (4.6 kB of app_js_kb): what of the page reads zstd?');
});

test("the app's bundle throws what ghostty-web's left-out parts throw, without the words", () => {
  const bundled = asBundled(readFileSync(GHOSTTY, 'utf8'));
  const out = withoutLeftOutWords(bundled);
  for (const words of [LOADER_LEFT_OUT, WASM_CONFIG_LEFT_OUT, OPTIONS_LEFT_OUT, ...OUT_OF_TURN]) {
    assert.ok(bundled.includes(JSON.stringify(words)));
    assert.equal(out.includes(words), false);
  }
  // Each throw is where it was, and nothing else changed.
  const thrown = (code: string): number => code.split('throw new Error(').length;
  assert.equal(thrown(out), thrown(bundled));
  assert.equal(out.replaceAll('new Error()', ''), bundled.replace(/new Error\("(?:Salsa's build of ghostty-web |Terminal )[^"]*"\)/g, ''));
  // What isn't the caller's doing keeps its words.
  for (const kept of ['Failed to get 2D rendering context', 'Failed to create terminal']) assert.ok(out.includes(kept), kept);
  // A module without one of them is another ghostty-web than this was written for.
  assert.throws(() => withoutLeftOutWords(bundled.replace(JSON.stringify(OPTIONS_LEFT_OUT), '"x"')), /doesn't throw/);
});
