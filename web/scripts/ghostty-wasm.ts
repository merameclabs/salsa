// ghostty-web's module carries its WebAssembly a second time, as a base64 `data:` URL (564 kB,
// about 170 kB gzipped) that `Ghostty.load()` reads when it is called with no path. Salsa never
// calls it so: every terminal gets a `Ghostty` on the module compiled from the `ghostty-vt.wasm`
// asset (packages/client/src/emulator.ts, `newGhostty`), and the pages' CSP wouldn't let a
// `data:` URL be fetched anyway. So the builds that bundle ghostty-web (the client package's and
// Salsa's page's) leave the payload out: `Ghostty.load()` with no path then fails on an empty
// module instead of working, and nothing else changes.
//
// The same function (`Ghostty.loadFromPath`, which Salsa never calls either) reads a file under
// Node by a dynamic import of `fs/promises`, which ghostty-web's own browser build made a stub: an
// empty module, `__vite-browser-external-HASH.js`, whose `readFile` is undefined, so the call
// throws into the `catch {}` around it and the path is fetched. A dynamic import in a bundle
// brings Vite's preload helper and the bundler's runtime with it (1.5 kB of `salsa-client.js`,
// gzipped, and the app carried the helper twice). The builds put the stub's
// empty object in the import's place, which throws the same way.
//
// Its six enums (`Key`, `CellFlags`…: TypeScript's, compiled) also map each value back to its
// member's name (`Q[Q.KP_ENTER = 97] = "KP_ENTER"`), which nothing reads: ghostty-web and Salsa
// only ever read a member (`Key.KP_ENTER`). So the builds write each enum as the object of its
// members (`{ KP_ENTER: 97, … }`): 0.75 kB less of app_js_kb and of `salsa-client.js`, gzipped.
// Reading one of them by index (`Key[n]`) fails the build.
//
// Then each read of a member inside the module (`o.KP_ENTER`) is the member's number (`97`), and
// an enum nothing else reads is left out with it: `Key`'s 175 members by name were 1.3 kB of
// app_js_kb, gzipped, read only by the module's own map of key codes (`Backquote: o.GRAVE`).
// The exported ones (`CellFlags`, which Salsa reads,
// and `KeyEncoderOption`) keep their objects. This reads the module's syntax: an enum's name bound
// anywhere else in the module, a member it doesn't have, or a write to one fails the build.
//
// Last, ghostty-web's loader goes: `Ghostty.load()` and `Ghostty.loadFromPath()` (static methods,
// which no bundler leaves out unused), and what `init()` and `getGhostty()` share, a Ghostty
// loaded once for every terminal, with the example code in `getGhostty()`'s error. Salsa gives
// each terminal a Ghostty of its own (`newGhostty`), so none of it ever ran: 0.5 kB of app_js_kb,
// gzipped. `init()` and `getGhostty()` (which
// `new Terminal()` calls when it is given no `ghostty`) throw `LOADER_LEFT_OUT` instead.
//
// And its `InputHandler` encodes no key (`withoutKeyEncoding`): every Salsa terminal is made with
// `disableStdin`, so the bytes ghostty-web's key encoder made for a key went nowhere (a live
// terminal's keys are Salsa's own, terminal-session.ts). What the handler does to a key's event
// (`preventDefault()`, `stopPropagation()`), which a recording's player still has, is unchanged;
// the encoder, its class and `Ghostty.createKeyEncoder` go: 0.58 kB of app_js_kb, gzipped. Its map
// of key codes then only says which codes are keys, and which of them it writes itself: a pattern
// of the codes (`alternation`), 0.24 kB. More goes the same way:
//
// - `Terminal.buildWasmConfig` throws (`withoutWasmConfig`): Salsa installs its own on each
//   terminal before `open()`, the first to call it, so ghostty-web's (with `parseColorToHex`) never
//   ran: 0.2 kB.
// - `Terminal.handleOptionChange` throws (`withoutOptionChanges`): nothing sets an option of an open
//   terminal, so what it did (the font's and the cursor's changes) never ran: 0.23 kB.
// - The properties only ghostty-web reads and writes are written short (`SHORT_PROPERTIES`,
//   `withShortProperties`): a minifier keeps a property's name, and about 180 of them were 1.03 kB.

import path from 'node:path';
import { parseSync, type Plugin } from 'vite';

const EMBEDDED = /"data:application\/wasm;base64,[A-Za-z0-9+/=]+"/g;
const EMPTY = '"data:application/wasm;base64,"';

const STUB_IMPORT = /\(await import\("\.\/__vite-browser-external-[0-9a-f]+\.js"\)\)/g;
const STUB = '({})';

/**
 * ghostty-web's module without its dynamic import of the `fs/promises` stub. Throws when the
 * module doesn't hold exactly one, as `withoutEmbeddedWasm` does.
 */
export function withoutStubImport(code: string): string {
  const found = code.match(STUB_IMPORT)?.length ?? 0;
  if (found !== 1) {
    throw new Error(`ghostty-web's module holds ${found} dynamic imports of its fs/promises stub, not 1 (web/scripts/ghostty-wasm.ts)`);
  }
  return code.replace(STUB_IMPORT, STUB);
}

// An enum as TypeScript compiles it: `NAME = /* @__PURE__ */ ((Q) => (Q[Q.A = 0] = "A", …, Q))(NAME || {})`.
// NAME starts where a word does: tried at each letter of a long word (the module's base64), it took
// seconds.
const ENUM = /(?<![\w$])([A-Za-z_$][\w$]*) = \/\* @__PURE__ \*\/ \(\(Q\) => \(((?:Q\[Q\.[A-Z][A-Z0-9_]* = \d+\] = "[A-Z][A-Z0-9_]*", )+)Q\)\)\(\1 \|\| \{\}\)/g;
const ENUM_MEMBER = /Q\[Q\.([A-Z][A-Z0-9_]*) = (\d+)\] = "([A-Z][A-Z0-9_]*)", /g;

/**
 * ghostty-web's module with each enum an object of its members (`NAME = { A: 0, … }`), without the
 * map back to their names, and how many enums it holds. Throws when it holds none, or when the
 * module reads one by index: the names would be needed then.
 */
export function withoutEnumNames(code: string): { code: string; enums: number; members: Map<string, Map<string, number>> } {
  const names: string[] = [];
  const byName = new Map<string, Map<string, number>>();
  const out = code.replace(ENUM, (_enum, name: string, members: string) => {
    names.push(name);
    const values = new Map<string, number>();
    byName.set(name, values);
    const pairs = [...members.matchAll(ENUM_MEMBER)].map(([, member, value, back]) => {
      if (member !== back) throw new Error(`ghostty-web's enum ${name} maps ${value} back to ${back}, not ${member} (web/scripts/ghostty-wasm.ts)`);
      values.set(member!, Number(value));
      return `${member}: ${value}`;
    });
    return `${name} = { ${pairs.join(', ')} }`;
  });
  if (names.length === 0) throw new Error("ghostty-web's module holds no enum written as TypeScript writes one (web/scripts/ghostty-wasm.ts)");
  for (const name of names) {
    if (new RegExp(`(?<![\\w.$])${name.replace(/\$/g, '\\$')}\\[`).test(out)) {
      throw new Error(`ghostty-web's module reads its enum ${name} by index, which needs the names (web/scripts/ghostty-wasm.ts)`);
    }
  }
  if (out.includes('Q[Q.')) throw new Error("ghostty-web's module holds an enum this can't read (web/scripts/ghostty-wasm.ts)");
  return { code: out, enums: names.length, members: byName };
}

type Node = { type: string; start: number; end: number; [key: string]: unknown };

const isNode = (v: unknown): v is Node => typeof v === 'object' && v !== null && typeof (v as { type?: unknown }).type === 'string';

/** ghostty-web's module parsed: its program and comments. Throws when it doesn't parse. */
function parse(code: string): { program: Node; comments: Array<{ start: number; end: number }> } {
  const parsed = parseSync('ghostty-web.js', code);
  if (parsed.errors.length > 0) throw new Error(`ghostty-web's module doesn't parse: ${parsed.errors[0]!.message} (web/scripts/ghostty-wasm.ts)`);
  return { program: parsed.program as unknown as Node, comments: parsed.comments };
}

/** Calls `visit` on each of `node`'s children, with the key that holds it. */
function eachChild(node: Node, visit: (child: Node, key: string) => void): void {
  for (const [key, v] of Object.entries(node)) {
    if (Array.isArray(v)) for (const c of v) isNode(c) && visit(c, key);
    else if (isNode(v)) visit(v, key);
  }
}

/** `code` with each cut's text in place of its span. */
function withCuts(code: string, cuts: Array<{ start: number; end: number; text: string }>): string {
  let out = code;
  for (const { start, end, text } of [...cuts].sort((a, b) => b.start - a.start)) out = out.slice(0, start) + text + out.slice(end);
  return out;
}

/** The identifiers a pattern binds (`a`, `{ a, b: [c] }`, `d = 1`, `...e`). */
function bound(pattern: unknown, out: Node[]): void {
  if (!isNode(pattern)) return;
  switch (pattern.type) {
    case 'Identifier':
      out.push(pattern);
      return;
    case 'ObjectPattern':
      for (const p of pattern['properties'] as Node[]) bound(p.type === 'RestElement' ? p['argument'] : p['value'], out);
      return;
    case 'ArrayPattern':
      for (const p of pattern['elements'] as unknown[]) bound(p, out);
      return;
    case 'AssignmentPattern':
      bound(pattern['left'], out);
      return;
    case 'RestElement':
      bound(pattern['argument'], out);
      return;
    default:
      throw new Error(`ghostty-web's module binds a name with a ${pattern.type}, which this can't read (web/scripts/ghostty-wasm.ts)`);
  }
}

/**
 * The module with each read of an enum's member (`NAME.MEMBER`, `members` from `withoutEnumNames`)
 * written as its number, and how many reads it wrote. Throws when an enum's name is bound more
 * than once in the module (a read could be of another binding), when a read names no member of
 * its enum, and when one is written to.
 */
export function withEnumReadsInlined(code: string, members: ReadonlyMap<string, ReadonlyMap<string, number>>): { code: string; reads: number } {
  const { program } = parse(code);
  const bindings: Node[] = [];
  const reads: Array<{ node: Node; value: number; object: boolean }> = [];
  const visit = (node: Node, parent: Node | null, key: string) => {
    switch (node.type) {
      case 'VariableDeclarator':
        bound(node['id'], bindings);
        break;
      case 'FunctionDeclaration':
      case 'FunctionExpression':
      case 'ArrowFunctionExpression':
        for (const p of node['params'] as unknown[]) bound(p, bindings);
        if (isNode(node['id'])) bindings.push(node['id']);
        break;
      case 'ClassDeclaration':
      case 'ClassExpression':
        if (isNode(node['id'])) bindings.push(node['id']);
        break;
      case 'CatchClause':
        bound(node['param'], bindings);
        break;
      case 'ImportSpecifier':
      case 'ImportDefaultSpecifier':
      case 'ImportNamespaceSpecifier':
        bound(node['local'], bindings);
        break;
      case 'MemberExpression': {
        const object = node['object'] as Node;
        const property = node['property'] as Node;
        const values = object.type === 'Identifier' && node['computed'] !== true ? members.get(object['name'] as string) : undefined;
        if (values === undefined) break;
        const name = `${object['name'] as string}.${property['name'] as string}`;
        const value = values.get(property['name'] as string);
        if (value === undefined) throw new Error(`ghostty-web's module reads ${name}, which its enum doesn't have (web/scripts/ghostty-wasm.ts)`);
        const written =
          (parent?.type === 'AssignmentExpression' && key === 'left') ||
          parent?.type === 'UpdateExpression' ||
          (parent?.type === 'UnaryExpression' && parent['operator'] === 'delete');
        if (written) throw new Error(`ghostty-web's module writes ${name} (web/scripts/ghostty-wasm.ts)`);
        if (code.slice(node.start, node.end) !== name) throw new Error(`ghostty-web's module reads ${name} where this can't rewrite it (web/scripts/ghostty-wasm.ts)`);
        reads.push({ node, value, object: parent?.type === 'MemberExpression' && key === 'object' });
        break;
      }
    }
    eachChild(node, (child, k) => visit(child, node, k));
  };
  visit(program, null, '');
  for (const name of members.keys()) {
    const n = bindings.filter((b) => b['name'] === name).length;
    if (n !== 1) throw new Error(`ghostty-web's module binds its enum's name ${name} ${n} times, not once (web/scripts/ghostty-wasm.ts)`);
  }
  const cuts = reads.map(({ node, value, object }) => ({ start: node.start, end: node.end, text: object ? `(${value})` : String(value) }));
  return { code: withCuts(code, cuts), reads: reads.length };
}

/**
 * ghostty-web's module without the base64 copy of its WebAssembly. Throws when the module doesn't
 * hold exactly one: a new ghostty-web that embeds it differently must be looked at, not bundled
 * whole again.
 */
export function withoutEmbeddedWasm(code: string): string {
  const found = code.match(EMBEDDED)?.length ?? 0;
  if (found !== 1) {
    throw new Error(`ghostty-web's module holds ${found} embedded WebAssembly data: URLs, not 1 (web/scripts/ghostty-wasm.ts)`);
  }
  return code.replace(EMBEDDED, EMPTY);
}

/** What ghostty-web's `init()` and `getGhostty()` throw in Salsa's builds. */
export const LOADER_LEFT_OUT = "Salsa's build of ghostty-web has no loader: give each Terminal its own ghostty (web/scripts/ghostty-wasm.ts)";

/**
 * ghostty-web's module without its loader: `Ghostty`'s static `load` and `loadFromPath` left out,
 * and the bodies of `init` and `getGhostty` a throw of `LOADER_LEFT_OUT`. Throws when the module
 * doesn't export each of them as this reads it, or still reads `load` or `loadFromPath` of
 * `Ghostty` after.
 */
export function withoutLoader(code: string): string {
  const body = parse(code).program['body'] as Node[];
  const local = (exported: string): string => {
    for (const node of body) {
      if (node.type !== 'ExportNamedDeclaration') continue;
      for (const spec of node['specifiers'] as Node[]) {
        if ((spec['exported'] as Node)['name'] === exported) return (spec['local'] as Node)['name'] as string;
      }
    }
    throw new Error(`ghostty-web's module exports no ${exported} (web/scripts/ghostty-wasm.ts)`);
  };
  const declared = (name: string, type: string): Node => {
    const found = body.filter((n) => n.type === type && (n['id'] as Node | null)?.['name'] === name);
    if (found.length !== 1) throw new Error(`ghostty-web's module declares ${found.length} ${type}s named ${name}, not 1 (web/scripts/ghostty-wasm.ts)`);
    return found[0]!;
  };
  const ghostty = local('Ghostty');
  const cuts: Array<{ start: number; end: number; text: string }> = [];
  const methods = ((declared(ghostty, 'ClassDeclaration')['body'] as Node)['body'] as Node[]).filter(
    (m) => m.type === 'MethodDefinition' && m['static'] === true && ['load', 'loadFromPath'].includes((m['key'] as Node)['name'] as string),
  );
  if (methods.length !== 2) throw new Error(`ghostty-web's Ghostty has ${methods.length} of the static load and loadFromPath, not 2 (web/scripts/ghostty-wasm.ts)`);
  for (const m of methods) cuts.push({ start: m.start, end: m.end, text: '' });
  for (const name of ['init', 'getGhostty']) {
    const fn = declared(local(name), 'FunctionDeclaration')['body'] as Node;
    cuts.push({ start: fn.start, end: fn.end, text: `{\n  throw new Error(${JSON.stringify(LOADER_LEFT_OUT)});\n}` });
  }
  const out = withCuts(code, cuts);
  if (new RegExp(`(?<![\\w$.])${ghostty.replace(/\$/g, '\\$')}\\.(load|loadFromPath)\\b`).test(out)) {
    throw new Error("ghostty-web's module still reads Ghostty's load or loadFromPath (web/scripts/ghostty-wasm.ts)");
  }
  return out;
}

/**
 * The methods of ghostty-web's classes that nothing calls: neither the module (each name is
 * written in it once, where it is defined) nor Salsa, its tests included (build-package.test.ts
 * reads Salsa's sources and tests for each). A class's methods are never left out unused, as a function is, so the builds do.
 */
export const UNUSED_METHODS = [
  'getColors',
  'observeResize',
  'invalidateRows',
  'writeln',
  'getFgColor',
  'getBgColor',
  'deselect',
  'isStrikethrough',
  'setKittyFlags',
  'onBufferChange',
  'isUnderline',
  'isInvisible',
  'isInverse',
  '_fireBufferChange',
  'isItalic',
  'isBlink',
  'isFaint',
  'remeasureFont',
  'isBold',
  'isDim',
  'scrollPages',
  'isDirty',
  'isWrapped',
  'getCode',
  'getNullCell',
  'isActive',
  'getWidth',
  'getFgColorMode',
  'getBgColorMode',
  'baseY',
  'registerLinkProvider',
  'loadAddon',
] as const;

/** Methods of its `Terminal`'s that nothing calls, each with the method of the same name of its
 * `SelectionManager` that it alone calls. */
export const UNUSED_PAIRS = ['selectAll', 'selectLines', 'getSelectionPosition'] as const;

/**
 * ghostty-web's module without the class methods (and getters) named in `names`, each the name of
 * `each` methods. Throws when a name isn't of so many, or is written anywhere else in the module's
 * code (its comments and those methods aside): something may call it then.
 */
export function withoutMethods(code: string, names: readonly string[], each = 1): string {
  const { program, comments } = parse(code);
  const wanted = new Set(names);
  const found = new Map<string, Node[]>();
  const visit = (node: Node) => {
    if (node.type === 'MethodDefinition' && node['computed'] !== true) {
      const key = node['key'] as Node;
      const name = key['name'] as string;
      if (key.type === 'Identifier' && wanted.has(name)) found.set(name, [...(found.get(name) ?? []), node]);
    }
    eachChild(node, visit);
  };
  visit(program);
  // The code without its comments (each a run of spaces as long), where a name is counted.
  let bare = code;
  for (const c of comments) bare = bare.slice(0, c.start) + ' '.repeat(c.end - c.start) + bare.slice(c.end);
  const cuts: Array<{ start: number; end: number; text: string }> = [];
  for (const name of names) {
    const methods = found.get(name) ?? [];
    if (methods.length !== each) throw new Error(`ghostty-web's module defines ${methods.length} methods named ${name}, not ${each} (web/scripts/ghostty-wasm.ts)`);
    const named = [...bare.matchAll(new RegExp(`(?<![\\w$])${name.replace(/\$/g, '\\$')}(?![\\w$])`, 'g'))];
    if (named.some(({ index }) => !methods.some((m) => index >= m.start && index < m.end))) throw new Error(`ghostty-web's module names ${name} ${named.length} times: something may call it (web/scripts/ghostty-wasm.ts)`);
    for (const m of methods) cuts.push({ start: m.start, end: m.end, text: '' });
  }
  return withCuts(code, cuts);
}

/**
 * A regular expression's source that matches each of `words` whole and nothing else: their trie,
 * with each set of last characters a class (`Key[A-Z]`, `F(?:1[0-9]?|2[0-4]?|[3-9])`). The words
 * are of letters and digits only (throws otherwise), so nothing needs escaping.
 */
export function alternation(words: readonly string[]): string {
  type Trie = { kids: Map<string, Trie>; end: boolean };
  const root: Trie = { kids: new Map(), end: false };
  for (const word of words) {
    if (!/^[A-Za-z0-9]+$/.test(word)) throw new Error(`${JSON.stringify(word)} isn't of letters and digits (web/scripts/ghostty-wasm.ts)`);
    let node = root;
    for (const c of word) {
      if (!node.kids.has(c)) node.kids.set(c, { kids: new Map(), end: false });
      node = node.kids.get(c)!;
    }
    node.end = true;
  }
  const charClass = (chars: string[]): string => {
    const codes = chars.map((c) => c.charCodeAt(0)).sort((a, b) => a - b);
    let out = '';
    for (let i = 0; i < codes.length; ) {
      let j = i;
      while (j + 1 < codes.length && codes[j + 1] === codes[j]! + 1) j++;
      out += j - i >= 2 ? `${String.fromCharCode(codes[i]!)}-${String.fromCharCode(codes[j]!)}` : String.fromCharCode(...codes.slice(i, j + 1));
      i = j + 1;
    }
    return `[${out}]`;
  };
  const emit = (node: Trie): string => {
    const leaves = [...node.kids].filter(([, k]) => k.kids.size === 0).map(([c]) => c);
    const parts = [...node.kids].filter(([, k]) => k.kids.size > 0).map(([c, k]) => c + emit(k));
    if (leaves.length === 1) parts.push(leaves[0]!);
    else if (leaves.length > 1) parts.push(charClass(leaves));
    const one = parts.length === 1 && (parts[0]!.length === 1 || /^\[[^\]]*\]$/.test(parts[0]!));
    if (node.end) return one ? `${parts[0]}?` : `(?:${parts.join('|')})?`;
    return parts.length === 1 ? parts[0]! : `(?:${parts.join('|')})`;
  };
  return emit(root);
}

/** What ghostty-web's `Terminal.buildWasmConfig` throws in Salsa's builds. */
export const WASM_CONFIG_LEFT_OUT = "Salsa's build of ghostty-web builds no WASM config: each Terminal is given its own (installWasmConfig, packages/client/src/emulator.ts)";

/** What ghostty-web's `Terminal.handleOptionChange` throws in Salsa's builds: what a terminal's
 * options are set to once it is open (`terminal.options.fontSize = 16`). */
export const OPTIONS_LEFT_OUT = "Salsa's build of ghostty-web takes no option once a Terminal is open: give it to new Terminal() (web/scripts/ghostty-wasm.ts)";

/** The methods `withoutWasmConfig` and `withoutOptionChanges` leave nothing to call: what turned
 * a theme's colours into the config's, and what an option's change did. */
export const LEFT_OUT_METHODS = ['parseColorToHex', 'handleFontChange', 'setFontSize', 'setFontFamily', 'setCursorStyle', 'setCursorBlink'] as const;

/** The one class of the module's top level (`body`) that it exports as `exported`, or null. */
function exportedClass(body: Node[], exported: string): Node | null {
  let local: string | null = null;
  for (const node of body) {
    if (node.type !== 'ExportNamedDeclaration') continue;
    for (const spec of node['specifiers'] as Node[]) if ((spec['exported'] as Node)['name'] === exported) local = (spec['local'] as Node)['name'] as string;
  }
  const classes = body.filter((n) => n.type === 'ClassDeclaration' && (n['id'] as Node | null)?.['name'] === local);
  return local !== null && classes.length === 1 ? classes[0]! : null;
}

/** The module with the body of the class exported as `Terminal`'s method `name` a throw of
 * `message`. Throws when the class hasn't one such method. */
function withTerminalMethodThrowing(code: string, name: string, message: string): string {
  const terminal = exportedClass(parse(code).program['body'] as Node[], 'Terminal');
  const members = terminal === null ? [] : ((terminal['body'] as Node)['body'] as Node[]);
  const found = members.filter((m) => m.type === 'MethodDefinition' && (m['key'] as Node)['name'] === name && m['static'] !== true);
  if (found.length !== 1) throw new Error(`ghostty-web's Terminal has ${found.length} methods ${name}, not 1 (web/scripts/ghostty-wasm.ts)`);
  const fn = (found[0]!['value'] as Node)['body'] as Node;
  return withCuts(code, [{ start: fn.start, end: fn.end, text: `{\n    throw new Error(${JSON.stringify(message)});\n  }` }]);
}

/**
 * ghostty-web's module with a `Terminal.buildWasmConfig` that throws `WASM_CONFIG_LEFT_OUT`: every
 * Salsa terminal has its own installed before `open()`, which is the first to call it
 * (`installWasmConfig`; build-package.test.ts reads that in Salsa's sources), so ghostty-web's,
 * which turned the theme's colours into the config's (`parseColorToHex`), never ran.
 */
export function withoutWasmConfig(code: string): string {
  return withTerminalMethodThrowing(code, 'buildWasmConfig', WASM_CONFIG_LEFT_OUT);
}

/**
 * ghostty-web's module with a `Terminal.handleOptionChange` that throws `OPTIONS_LEFT_OUT`: it ran
 * when an option of an open terminal was set (its `options` are a Proxy), which neither ghostty-web
 * nor Salsa does (build-package.test.ts reads that in Salsa's sources, tests, tools and checks), so
 * what it did (the font's and the cursor's changes) never ran. Setting one now fails, loudly.
 */
export function withoutOptionChanges(code: string): string {
  return withTerminalMethodThrowing(code, 'handleOptionChange', OPTIONS_LEFT_OUT);
}

/** The methods `withoutKeyEncoding` leaves nothing to call: `Ghostty`'s, which made the encoder. */
export const ENCODER_METHODS = ['createKeyEncoder'] as const;

/**
 * ghostty-web's module with an `InputHandler` that encodes no key: the end of its `handleKeyDown`,
 * which asks the key encoder for a key's bytes (and the terminal for its cursor-key mode) and
 * hands them on with `preventDefault()` and `stopPropagation()`, does only those two; the keys it
 * wrote itself without modifiers (Enter, Tab, F1…, by a `switch` of their bytes) are only
 * `preventDefault()`ed, as they were; and its constructor makes no encoder. Every Salsa terminal
 * is made with `disableStdin`, so the bytes went nowhere (build-package.test.ts reads that in
 * Salsa's sources): what a key does to its event, which a recording's player still has, is
 * unchanged. Throws when the class, the method or its constructor's encoder isn't as this reads
 * it, or when the class still names its encoder after.
 */
export function withoutKeyEncoding(code: string): string {
  const { program } = parse(code);
  const body = program['body'] as Node[];
  const refuse = (what: string): never => {
    throw new Error(`ghostty-web's InputHandler ${what} (web/scripts/ghostty-wasm.ts)`);
  };
  const klass = exportedClass(body, 'InputHandler') ?? refuse('is no class this can read');
  const members = (klass['body'] as Node)['body'] as Node[];
  const method = (name: string): Node => {
    const found = members.filter((m) => m.type === 'MethodDefinition' && (m['key'] as Node)['name'] === name);
    if (found.length !== 1) refuse(`has ${found.length} methods named ${name}, not 1`);
    return found[0]!['value'] as Node;
  };
  const cuts: Array<{ start: number; end: number; text: string }> = [];
  const src = (n: Node) => code.slice(n.start, n.end);

  // The constructor's `this.encoder = A.createKeyEncoder()`, one of a sequence of assignments.
  const encoders: Array<{ node: Node; list: Node[] }> = [];
  const findEncoder = (node: Node) => {
    if (node.type === 'SequenceExpression') {
      const list = node['expressions'] as Node[];
      for (const e of list) if (e.type === 'AssignmentExpression' && /^this\.encoder = [\w$]+\.createKeyEncoder\(\)$/.test(src(e))) encoders.push({ node: e, list });
    }
    eachChild(node, findEncoder);
  };
  findEncoder(method('constructor'));
  if (encoders.length !== 1) refuse(`makes ${encoders.length} key encoders in its constructor, not 1`);
  const { node: made, list } = encoders[0]!;
  const at = list.indexOf(made);
  cuts.push(at < list.length - 1 ? { start: made.start, end: list[at + 1]!.start, text: '' } : { start: list[at - 1]!.end, end: made.end, text: '' });

  const handler = method('handleKeyDown');
  const event = ((handler['params'] as Node[])[0]?.['name'] as string | undefined) ?? refuse('handles a key with no event');
  const statements = (handler['body'] as Node)['body'] as Node[];
  // `if (MODS) { let C = null; switch (KEY) { case …: C = "…"; break; … } if (C !== null) { … } }`
  const written = statements.filter((s) => s.type === 'IfStatement' && s['alternate'] === null && ((s['consequent'] as Node)['body'] as Node[] | undefined)?.some((c) => c.type === 'SwitchStatement'));
  if (written.length !== 1) refuse(`has ${written.length} switches of the keys it writes itself, not 1`);
  const block = written[0]!;
  const inner = (block['consequent'] as Node)['body'] as Node[];
  const choice = inner.find((c) => c.type === 'SwitchStatement')!;
  const cases = choice['cases'] as Node[];
  if (inner.length !== 3 || cases.some((c) => c['test'] === null)) refuse("writes its keys' bytes in a way this can't read");
  // The map of codes (`const u = { KeyA: o.A, … }`, which `mapKeyCode` reads as `u[A] ?? null`) is
  // only a set of codes now, and one of them a key written above or not: a pattern of the codes, and
  // the written ones' codes.
  const mapper = method('mapKeyCode');
  const read = ((mapper['body'] as Node)['body'] as Node[])[0];
  const lookup = /^return ([\w$]+)\[([\w$]+)\] \?\? null;$/.exec(read === undefined ? '' : src(read));
  if (lookup === null) refuse("maps a key's code in a way this can't read");
  const [, map, code_] = lookup!;
  const maps = body.filter((n) => n.type === 'VariableDeclaration' && (n['declarations'] as Node[]).length === 1 && ((n['declarations'] as Node[])[0]!['id'] as Node)['name'] === map);
  const entries = maps.length === 1 ? ((((maps[0]!['declarations'] as Node[])[0]!['init'] as Node | null)?.['properties'] as Node[] | undefined) ?? []) : [];
  if (entries.length === 0 || entries.some((e) => e.type !== 'Property' || e['computed'] === true || (e['key'] as Node).type !== 'Identifier' || (e['value'] as Node).type !== 'MemberExpression')) {
    refuse(`maps a key's code with no object of codes named ${map} this can read`);
  }
  // The map's name, as a name (not a property): where it is declared, and where mapKeyCode reads it.
  let named = 0;
  const count = (node: Node, parent: Node | null, key: string) => {
    if (node.type === 'Identifier' && node['name'] === map) {
      const property = (parent?.type === 'MemberExpression' && key === 'property' && parent['computed'] !== true) || (parent?.type === 'Property' && key === 'key' && parent['shorthand'] !== true);
      if (!property) named++;
    }
    eachChild(node, (child, k) => count(child, node, k));
  };
  count(program, null, '');
  if (named !== 2) refuse(`has its map of codes ${map} named ${named} times, not where it is declared and read`);
  const codes = entries.map((e) => (e['key'] as Node)['name'] as string);
  const tests = new Set(cases.map((c) => src(c['test'] as Node)));
  const written_ = entries.filter((e) => tests.has(src(e['value'] as Node))).map((e) => JSON.stringify((e['key'] as Node)['name']));
  if (written_.length < tests.size) refuse('writes a key no code maps to');
  cuts.push({ start: maps[0]!.start, end: maps[0]!.end, text: `const ${map} = /^${alternation(codes)}$/;` });
  cuts.push({ start: read!.start, end: read!.end, text: `return ${map}.test(${code_}) ? ${code_} : null;` });
  cuts.push({
    start: block.start,
    end: block.end,
    text: `if ((${src(block['test'] as Node)}) && [${written_.join(', ')}].includes(${src(choice['discriminant'] as Node)})) {\n      ${event}.preventDefault();\n      return;\n    }`,
  });
  // The last two: `const E = b.PRESS;` and the `try` that encodes the key.
  const [press, encode] = statements.slice(-2);
  if (press?.type !== 'VariableDeclaration' || encode?.type !== 'TryStatement' || !src(encode).includes('this.encoder.encode(')) refuse("encodes a key in a way this can't read");
  cuts.push({ start: press!.start, end: encode!.end, text: `${event}.preventDefault(), ${event}.stopPropagation();` });

  const out = withCuts(code, cuts);
  const again = exportedClass(parse(out).program['body'] as Node[], 'InputHandler')!;
  if (/\bencoder\b/.test(out.slice(again.start, again.end).replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, ''))) refuse('still names its encoder');
  return out;
}

/**
 * The properties of ghostty-web's classes that only ghostty-web reads and writes: each one a
 * method, getter or field of a class of the module, or written as `this.NAME =`; never a name of
 * the browser's or JavaScript's (TypeScript's lib), never a word of a string in the module (an
 * option's name, which a `switch` reads, or a key read as `obj["NAME"]`), and never a word of
 * Salsa's sources, tests, tools or checks, which may reach into a terminal (build-package.test.ts
 * holds all four). A minifier keeps a property's name, so the builds write each one short.
 */
export const SHORT_PROPERTIES = [
  'SCROLLBAR_FADE_DURATION_MS', 'SCROLLBAR_HIDE_DELAY_MS', '_alternateBuffer', '_cols',
  '_isResizing', '_isWrapped', '_lastCols', '_lastRows', '_length', '_normalBuffer',
  '_resizeDebounceTimer', '_resizeObserver', '_rows', '_terminal', 'absoluteRowToViewport',
  'addons', 'animateScroll', 'assertOpen', 'attachEventListeners',
  'autoScrollInterval', 'bellEmitter', 'boundContextMenuHandler', 'boundDocumentMouseMoveHandler',
  'boundMouseUpHandler', 'bufferChangeEmitter', 'bufferType', 'cacheLink', 'cellPool', 'charHeight',
  'charWidth', 'checkForTitleChange', 'cleanupComponents', 'clearDirty', 'clearDirtySelectionRows',
  'clearSelection', 'compositionEndListener', 'compositionStartListener',
  'compositionUpdateListener', 'copyToClipboard', 'currentBuffer', 'currentHoveredLink',
  'currentSelectionCoords', 'currentTitle', 'cursorBlinkInterval', 'cursorMoveEmitter',
  'customKeyEventHandler', 'customWheelEventHandler', 'dataEmitter',
  'dirtySelectionRows', 'extractModifiers', 'fadeInScrollbar', 'fadeOutScrollbar', 'findLinkRange',
  'getCell', 'getChars', 'getCodepoint', 'getDimensions', 'getDirtySelectionRows', 'getGrapheme',
  'getHyperlinkId', 'getHyperlinkUri', 'getLinkAt', 'getModeCallback', 'getScrollbackGrapheme',
  'getSelectionCoords', 'getWasmTerm', 'getWordAtCell', 'graphemeBuffer',
  'graphemeBufferPtr', 'handleClick', 'handleCompositionEnd', 'handleCompositionStart',
  'handleCompositionUpdate', 'handleMouseDown', 'handleMouseLeave', 'handleMouseMove',
  'handleMouseUp', 'handleOptionChange', 'handlePaste', 'handleWheel', 'hasBracketedPaste',
  'hasFocusEvents', 'hasMouseTracking', 'hasResponse', 'hideScrollbar', 'hoveredHyperlinkId',
  'hoveredLinkRange', 'initCellPool', 'invalidateBuffers', 'invalidateCache', 'isDraggingScrollbar',
  'isPositionInLink', 'isPrintableCharacter', 'isRowDirty', 'isRowWrapped', 'isSelecting',
  'keyEmitter', 'keydownListener', 'keypressListener', 'lastCursorPosition', 'lastCursorY',
  'lastViewportY', 'lineToText', 'linkCache', 'mapKeyCode', 'markClean',
  'markCurrentSelectionDirty', 'measureFont', 'mouseMoveThrottleTimeout', 'needsFullRedraw',
  'normalizeSelection', 'nullCell', 'onBell', 'onBellCallback', 'onCursorMove', 'onData',
  'onDataCallback', 'onKeyCallback', 'onRender', 'onResize', 'onSelectionChange',
  'onTitleChange', 'parseCellsIntoPool', 'pasteListener', 'pendingMouseMove', 'pixelToCell',
  'previousHoveredHyperlinkId', 'previousHoveredLinkRange', 'processMouseMove',
  'processScrollbarDrag', 'processTerminalResponses', 'provideLinks', 'readResponse',
  'registerProvider', 'renderCursor', 'renderEmitter', 'renderLine', 'renderScrollbar',
  'resizeEmitter', 'rgbToCSS', 'scanRow', 'scannedRows', 'scrollAnimationFrame',
  'scrollAnimationStartTime', 'scrollAnimationStartY', 'scrollEmitter', 'scrollLines',
  'scrollToBottom', 'scrollbarDragStart', 'scrollbarDragStartViewportY', 'scrollbarHideTimeout',
  'scrollbarVisible', 'selectionChangeEmitter',
  'selectionChangedEmitter', 'setCustomKeyEventHandler', 'setSelectionManager', 'showScrollbar',
  'smoothScrollTo',
  'startAutoScroll', 'startCursorBlink', 'startRenderLoop', 'stopCursorBlink', 'targetViewportY',
  'titleChangeEmitter', 'viewportBufferPtr', 'viewportBufferSize', 'viewportRowToAbsolute',
  'viewportY', 'writeInternal',
] as const;

/** Each of `names` and its short name: `$` and its place in the list, in base 36. */
export function shortNames(names: readonly string[]): Map<string, string> {
  return new Map(names.map((name, i) => [name, `$${i.toString(36)}`]));
}

/**
 * ghostty-web's module with each property named in `names` written short (`shortNames`): where a
 * member is read or written (`a.NAME`, `a?.NAME`), defined in a class, or a key of an object or of
 * a pattern that takes one apart (`{ NAME }` is `{ $0: NAME }`). Throws when a name is no
 * property the module defines (a class's member, or `this.NAME =`), when one is a word of a
 * string in it (it may be read by that name), or when a short name is in it already.
 */
export function withShortProperties(code: string, names: readonly string[]): string {
  const { program } = parse(code);
  const short = shortNames(names);
  const defined = new Set<string>();
  const words = new Set<string>();
  const cuts: Array<{ start: number; end: number; text: string }> = [];
  const key = (node: Node): string | null => (node.type === 'Identifier' && short.has(node['name'] as string) ? (node['name'] as string) : null);
  const visit = (node: Node) => {
    switch (node.type) {
      case 'MemberExpression': {
        const name = node['computed'] === true ? null : key(node['property'] as Node);
        if (name !== null) {
          const p = node['property'] as Node;
          cuts.push({ start: p.start, end: p.end, text: short.get(name)! });
        }
        break;
      }
      case 'AssignmentExpression': {
        const left = node['left'] as Node;
        if (left.type === 'MemberExpression' && left['computed'] !== true && (left['object'] as Node).type === 'ThisExpression') {
          defined.add((left['property'] as Node)['name'] as string);
        }
        break;
      }
      case 'MethodDefinition':
      case 'PropertyDefinition': {
        const name = node['computed'] === true ? null : key(node['key'] as Node);
        if (name !== null) {
          defined.add(name);
          const k = node['key'] as Node;
          cuts.push({ start: k.start, end: k.end, text: short.get(name)! });
        }
        break;
      }
      case 'Property': {
        const name = node['computed'] === true ? null : key(node['key'] as Node);
        if (name !== null) {
          const k = node['key'] as Node;
          if (node['shorthand'] === true) {
            const value = node['value'] as Node;
            cuts.push({ start: node.start, end: node.end, text: `${short.get(name)!}: ${code.slice(value.start, value.end)}` });
            // The value is the shorthand's own binding: its name isn't a property.
            return;
          }
          cuts.push({ start: k.start, end: k.end, text: short.get(name)! });
        }
        break;
      }
      case 'Literal':
        if (typeof node['value'] === 'string') for (const w of (node['value'] as string).match(/[A-Za-z_$][\w$]*/g) ?? []) words.add(w);
        break;
      case 'TemplateElement': {
        const value = node['value'] as { cooked: string | null; raw: string };
        for (const w of (value.cooked ?? value.raw).match(/[A-Za-z_$][\w$]*/g) ?? []) words.add(w);
        break;
      }
    }
    eachChild(node, visit);
  };
  visit(program);
  for (const name of names) {
    if (!defined.has(name)) throw new Error(`ghostty-web's module defines no property ${name} (web/scripts/ghostty-wasm.ts)`);
    if (words.has(name)) throw new Error(`ghostty-web's module writes ${name} in a string: it may be read by that name (web/scripts/ghostty-wasm.ts)`);
  }
  for (const s of short.values()) {
    if (new RegExp(`(?<![\\w$])\\${s}(?![\\w$])`).test(code)) throw new Error(`ghostty-web's module has a name ${s} already (web/scripts/ghostty-wasm.ts)`);
  }
  return withCuts(code, cuts);
}

/** ghostty-web's module as the builds bundle it: `withoutEmbeddedWasm`, `withoutStubImport`,
 * `withoutEnumNames`, `withoutLoader`, `withoutKeyEncoding`, `withoutWasmConfig`, `withoutOptionChanges`,
 * `withoutMethods` (`UNUSED_PAIRS`, `UNUSED_METHODS`, `ENCODER_METHODS` and `LEFT_OUT_METHODS`), `withEnumReadsInlined`, then
 * `withShortProperties` (`SHORT_PROPERTIES`). */
export function asBundled(code: string): string {
  const named = withoutEnumNames(withoutStubImport(withoutEmbeddedWasm(code)));
  const trimmed = withoutOptionChanges(withoutWasmConfig(withoutKeyEncoding(withoutLoader(named.code))));
  const inlined = withEnumReadsInlined(withoutMethods(withoutMethods(trimmed, UNUSED_PAIRS, 2), [...UNUSED_METHODS, ...ENCODER_METHODS, ...LEFT_OUT_METHODS]), named.members).code;
  return withShortProperties(inlined, SHORT_PROPERTIES);
}

/** What ghostty-web's `Terminal` throws at a caller that uses it out of turn: before `open()`,
 * after `dispose()`, or opened twice. */
export const OUT_OF_TURN = [
  'Terminal must be opened before use. Call terminal.open(parent) first.',
  'Terminal has been disposed',
  'Terminal is already open',
  'Terminal not open',
];

/** What the left-out parts throw (`LOADER_LEFT_OUT`, `WASM_CONFIG_LEFT_OUT`, `OPTIONS_LEFT_OUT`),
 * and `OUT_OF_TURN`: words for the developer of a page that calls ghostty-web as Salsa's build
 * can't, or out of turn. */
const LEFT_OUT_WORDS = [LOADER_LEFT_OUT, WASM_CONFIG_LEFT_OUT, OPTIONS_LEFT_OUT, ...OUT_OF_TURN];

/** `asBundled`'s module with each of those errors thrown without its words: for a bundle whose
 * own code is all that calls ghostty-web, and never so (Salsa's app's; 0.3 kB of app_js_kb,
 * gzipped). What ghostty-web says of a failure that isn't its caller's (no 2D context, no
 * memory, a terminal that didn't open) keeps its words. Throws when one of them isn't there to cut. */
export function withoutLeftOutWords(bundled: string): string {
  let out = bundled;
  for (const words of LEFT_OUT_WORDS) {
    const thrown = `new Error(${JSON.stringify(words)})`;
    if (!out.includes(thrown)) throw new Error(`ghostty-web's module, as bundled, doesn't throw ${JSON.stringify(words)} (web/scripts/ghostty-wasm.ts)`);
    out = out.replaceAll(thrown, 'new Error()');
  }
  return out;
}

/** The Vite plugin: applies `asBundled` to ghostty-web's own module; with `words` false, and
 * `withoutLeftOutWords` after it. */
export function ghosttyWithoutEmbeddedWasm({ words = true }: { words?: boolean } = {}): Plugin {
  return {
    name: 'salsa-ghostty-without-embedded-wasm',
    enforce: 'pre',
    transform(code, id) {
      if (!id.split('?')[0]!.endsWith(`${path.sep}ghostty-web${path.sep}dist${path.sep}ghostty-web.js`)) return null;
      const bundled = asBundled(code);
      return { code: words ? bundled : withoutLeftOutWords(bundled), map: null };
    },
  };
}
