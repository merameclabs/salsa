// A chunk's exports named as its own bindings.
//
// The bundler names what a chunk exports to the others with short names of its own (`$`, `An`,
// `Ar`…), and the minifier then renames the chunk's bindings, so its last statement maps each of
// them to its export name: `export{gs as $,zn as $n,…}`, 223 pairs in the design system's chunk,
// which gzip can't shrink (the two names have nothing to do with each other). The chunks that
// import them name them by those export names (`import{$ as e,$n as t,…}`), so they say the export
// name either way. With each export named as the binding it exports (`export{gs,zn,…}`, and
// `import{gs as e,zn as t,…}`) it is 0.48 kB less of app_js_kb, gzipped.
//
// Only a chunk that no chunk imports with `import()` is renamed: a lazily loaded view's exports are
// read as properties of its module object, by their names. A chunk whose export or import isn't
// plainly a list of names (`export *`, `import *`, a re-export, a binding exported twice) is left
// as it is. It runs on the code the minifier made, which no plugin after it rewrites; a build
// that writes source maps is left as it is too, as the import's new names would move what follows
// them on the line.
//
// Then a chunk's exports go to the chunks that import them by position (`withExportsByPosition`).
// Named, each import says two names that have nothing to do with each other, the exporter's
// binding and the importer's own (`import{gs as e,zn as t,…}`, 300 pairs in the two chunks of
// views that import the design system's). By position the exporter exports one list of its
// bindings (`export const $_=[gs,zn,…]`) and each importer takes it apart into its own
// (`import{$_ as $a}from"./ds.js";const[e,t,…]=$a`): the exporter's names are said once, in the
// exporter. 0.7 kB of app_js_kb, gzipped.
// A list is what its bindings were when the chunk had run, where an import is the binding itself,
// so only a binding that is never assigned goes into it (any other stays an export by name), and
// only when the exporter doesn't itself load an importer before it has run (a cycle of imports).
// The bindings both importers take come first, so each importer's pattern skips few: and a chunk
// is left as it was unless every importer's code is shorter for it (one that takes a single
// function from a chunk of many isn't).
//
// The renaming changes the chunks' bytes after the bundler has named each file by its content's
// hash (the minifier, whose names it reads, runs after the last hook that could change a chunk
// before that). The edge serves the assets as `immutable`, so a file name must never stand for two
// contents: a browser that cached a chunk of one build would pair it with another build's
// importer, and the app would not start. So each chunk whose code the renaming changed, and each
// chunk that names one of them (an import, an `import()`, the preload helper's list of files), is
// named anew by a hash of its own code and of every chunk it reaches (`renamedByContent`), and
// the pages (index.html, frame.html) and chunks that name it say the new name.

import { createHash } from 'node:crypto';

import type { Plugin } from 'vite';
import { parseSync } from 'rolldown/utils';

/** What the renaming reads and changes of a chunk. */
export interface ChunkCode {
  readonly fileName: string;
  code: string;
  exports: string[];
  readonly imports: readonly string[];
  readonly dynamicImports: readonly string[];
}

interface Node {
  readonly type: string;
  readonly start: number;
  readonly end: number;
  readonly [key: string]: unknown;
}

function body(chunk: ChunkCode): Node[] {
  const { program, errors } = parseSync(chunk.fileName, chunk.code, { sourceType: 'module', lang: 'js' });
  if (errors.length > 0) throw new Error(`${chunk.fileName}: ${errors.map((e) => e.message).join('; ')} (web/scripts/export-names.ts)`);
  return program.body as unknown as Node[];
}

/** An identifier's name; null for anything else (a string's name, or none). */
const nameOf = (n: unknown): string | null => {
  const node = n as { type?: string; name?: unknown } | null | undefined;
  return node?.type === 'Identifier' && typeof node.name === 'string' ? node.name : null;
};

/** `code` with each `[start, end, text]` put in place (the ranges don't overlap). */
function spliced(code: string, edits: Array<[number, number, string]>): string {
  let out = code;
  for (const [start, end, text] of [...edits].sort((a, b) => b[0] - a[0])) out = out.slice(0, start) + text + out.slice(end);
  return out;
}

/** The import's path from `from` to `to`, as the bundler writes it: both are in one directory. */
function importPath(from: string, to: string): string {
  const dir = from.split('/').slice(0, -1);
  const target = to.split('/');
  let common = 0;
  while (common < dir.length && common < target.length - 1 && dir[common] === target[common]) common++;
  const up = dir.length - common;
  return `${up === 0 ? './' : '../'.repeat(up)}${target.slice(common).join('/')}`;
}

/**
 * Names each export of the chunks no chunk loads with `import()` as the binding it exports, in
 * that chunk and in every chunk that imports it. Returns how many export names changed. Changes
 * `chunks`' code and exports in place; a chunk it can't read plainly is left whole.
 */
export function withLocalExportNames(chunks: readonly ChunkCode[]): number {
  const lazy = new Set(chunks.flatMap((c) => c.dynamicImports));
  let renamed = 0;
  for (const chunk of chunks) {
    if (lazy.has(chunk.fileName) || chunk.exports.length === 0) continue;
    const nodes = body(chunk);
    const exports = nodes.filter((n) => n.type === 'ExportNamedDeclaration' || n.type === 'ExportAllDeclaration' || n.type === 'ExportDefaultDeclaration');
    if (exports.length !== 1 || exports[0]!.type !== 'ExportNamedDeclaration' || exports[0]!['source'] !== null || exports[0]!['declaration'] !== null) continue;
    const statement = exports[0]!;
    const specifiers = statement['specifiers'] as Node[];
    const rename = new Map<string, string>();
    const locals = new Set<string>();
    let plain = true;
    for (const s of specifiers) {
      const local = nameOf(s['local']);
      const exported = nameOf(s['exported']);
      if (local === null || exported === null || exported === 'default' || locals.has(local)) plain = false;
      else {
        locals.add(local);
        rename.set(exported, local);
      }
    }
    if (!plain || ![...rename].some(([exported, local]) => exported !== local)) continue;
    // Each chunk that imports this one: its import of it must be a plain list of names.
    const importers: Array<{ chunk: ChunkCode; edits: Array<[number, number, string]> }> = [];
    for (const other of chunks) {
      if (other === chunk || !other.imports.includes(chunk.fileName)) continue;
      const from = importPath(other.fileName, chunk.fileName);
      const edits: Array<[number, number, string]> = [];
      let found = false;
      for (const n of body(other)) {
        const source = (n['source'] as { value?: unknown } | null | undefined)?.value;
        if (source !== from) continue;
        found = true;
        if (n.type !== 'ImportDeclaration') plain = false;
        for (const s of (n['specifiers'] as Node[] | undefined) ?? []) {
          const imported = nameOf(s['imported']);
          const local = nameOf(s['local']);
          const to = imported === null ? undefined : rename.get(imported);
          if (s.type !== 'ImportSpecifier' || local === null || to === undefined) plain = false;
          else edits.push([s.start, s.end, to === local ? local : `${to} as ${local}`]);
        }
      }
      // An importer whose import of it isn't written as `from` would keep the old names.
      if (!found) plain = false;
      importers.push({ chunk: other, edits });
    }
    if (!plain) continue;
    chunk.code = spliced(chunk.code, [[statement.start, statement.end, `export{${[...rename.values()].join(',')}};`]]);
    chunk.exports = [...rename.values()];
    for (const { chunk: other, edits } of importers) other.code = spliced(other.code, edits);
    renamed += [...rename].filter(([exported, local]) => exported !== local).length;
  }
  return renamed;
}

function walk(node: unknown, visit: (node: Node) => void): void {
  if (Array.isArray(node)) {
    for (const n of node) walk(n, visit);
  } else if (typeof node === 'object' && node !== null && typeof (node as Node).type === 'string') {
    visit(node as Node);
    for (const value of Object.values(node)) if (typeof value === 'object') walk(value, visit);
  }
}

/** The names `nodes` assign to, in any scope: `a = 1`, `a++`, `[a, { b }] = c`, `for (a of c)`. A
 * binding of one of these names may change after its chunk has run. */
function assigned(nodes: readonly Node[]): Set<string> {
  const names = new Set<string>();
  const target = (node: unknown): void => {
    const n = node as Node | null | undefined;
    if (n === null || n === undefined) return;
    if (n.type === 'Identifier') names.add(n['name'] as string);
    else if (n.type === 'ArrayPattern') for (const e of n['elements'] as unknown[]) target(e);
    else if (n.type === 'ObjectPattern') for (const p of n['properties'] as Node[]) target(p.type === 'RestElement' ? p['argument'] : p['value']);
    else if (n.type === 'AssignmentPattern') target(n['left']);
    else if (n.type === 'RestElement') target(n['argument']);
  };
  walk(nodes, (n) => {
    if (n.type === 'AssignmentExpression') target(n['left']);
    else if (n.type === 'UpdateExpression') target(n['argument']);
    else if ((n.type === 'ForOfStatement' || n.type === 'ForInStatement') && (n['left'] as Node).type !== 'VariableDeclaration') target(n['left']);
  });
  return names;
}

/** A name no identifier of `code` has: `$a`, `$b`… */
function fresh(code: string, taken: ReadonlySet<string> = new Set()): string {
  for (const c of 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ') {
    const name = `$${c}`;
    if (!taken.has(name) && !new RegExp(`(?<![\\w$])\\$${c}(?![\\w$])`).test(code)) return name;
  }
  throw new Error('no name is free for a list of exports (web/scripts/export-names.ts)');
}

/**
 * Gives each chunk's exports to the chunks that import them by position, where it is safe and
 * shorter (see the top of this file). Returns the chunks it changed, by their file names.
 * Changes `chunks`' code and exports in place.
 */
export function withExportsByPosition(chunks: readonly ChunkCode[]): string[] {
  const lazy = new Set(chunks.flatMap((c) => c.dynamicImports));
  const byName = new Map(chunks.map((c) => [c.fileName, c]));
  // Whether `from` loads `to` before it has run: by its imports, and theirs.
  const loads = (from: ChunkCode, to: ChunkCode): boolean => {
    const seen = new Set<string>();
    const todo = [...from.imports];
    while (todo.length > 0) {
      const file = todo.pop()!;
      if (seen.has(file)) continue;
      seen.add(file);
      if (file === to.fileName) return true;
      todo.push(...(byName.get(file)?.imports ?? []));
    }
    return false;
  };
  const changed: string[] = [];
  for (const chunk of chunks) {
    if (lazy.has(chunk.fileName) || chunk.exports.length === 0) continue;
    const nodes = body(chunk);
    const exports = nodes.filter((n) => n.type === 'ExportNamedDeclaration' || n.type === 'ExportAllDeclaration' || n.type === 'ExportDefaultDeclaration');
    if (exports.length !== 1 || exports[0]!.type !== 'ExportNamedDeclaration' || exports[0]!['source'] !== null || exports[0]!['declaration'] !== null) continue;
    const statement = exports[0]!;
    // Each export's binding, by its name.
    const local = new Map<string, string>();
    let plain = true;
    for (const s of statement['specifiers'] as Node[]) {
      const [binding, exported] = [nameOf(s['local']), nameOf(s['exported'])];
      if (binding === null || exported === null || exported === 'default' || local.has(exported)) plain = false;
      else local.set(exported, binding);
    }
    if (!plain) continue;
    const changes = assigned(nodes);
    // Each importer's import of this chunk: its statement, and its own name for each export.
    const importers: Array<{ chunk: ChunkCode; statement: Node; names: Map<string, string> }> = [];
    for (const other of chunks) {
      if (other === chunk || !other.imports.includes(chunk.fileName)) continue;
      const from = importPath(other.fileName, chunk.fileName);
      const found = body(other).filter((n) => (n['source'] as { value?: unknown } | null | undefined)?.value === from);
      const names = new Map<string, string>();
      if (found.length !== 1 || found[0]!.type !== 'ImportDeclaration' || loads(chunk, other)) plain = false;
      for (const s of (found[0]?.['specifiers'] as Node[] | undefined) ?? []) {
        const [imported, own] = [nameOf(s['imported']), nameOf(s['local'])];
        if (s.type !== 'ImportSpecifier' || imported === null || own === null || !local.has(imported) || names.has(imported)) plain = false;
        else names.set(imported, own);
      }
      importers.push({ chunk: other, statement: found[0]!, names });
    }
    if (!plain || importers.length === 0) continue;
    // The list: what an importer takes and nothing assigns, those most importers take first, then
    // those of the importer that takes fewest alone (the others skip them).
    const takers = (name: string) => importers.filter((i) => i.names.has(name));
    const alone = new Map(importers.map((i) => [i, [...i.names.keys()].filter((n) => takers(n).length === 1).length]));
    const weight = (name: string) => Math.min(...takers(name).map((i) => alone.get(i)!));
    const who = (name: string) => takers(name).map((i) => i.chunk.fileName).join(' ');
    const listed = [...local.keys()]
      .filter((name) => takers(name).length > 0 && !changes.has(local.get(name)!))
      .sort((a, b) => takers(b).length - takers(a).length || weight(a) - weight(b) || (who(a) < who(b) ? -1 : who(a) > who(b) ? 1 : 0));
    if (listed.length === 0) continue;
    const list = fresh(chunk.code);
    const named = [...local].filter(([name]) => !listed.includes(name));
    const spec = ([name, binding]: readonly [string, string]) => (name === binding ? name : `${binding} as ${name}`);
    const edits = importers.map((importer) => {
      const from = importPath(importer.chunk.fileName, chunk.fileName);
      const own = fresh(importer.chunk.code);
      const last = Math.max(...listed.map((name, at) => (importer.names.has(name) ? at : -1)));
      const kept = [...importer.names].filter(([name]) => !listed.includes(name)).map(([name, mine]) => (name === mine ? name : `${name} as ${mine}`));
      const pattern = listed.slice(0, last + 1).map((name) => importer.names.get(name) ?? '');
      const text = last === -1 ? null : `import{${[own === list ? list : `${list} as ${own}`, ...kept].join(',')}}from${JSON.stringify(from)};const[${pattern.join(',')}]=${own};`;
      return { importer, text };
    });
    const shorter = edits.every(({ importer, text }) => text === null || text.length < importer.statement.end - importer.statement.start);
    if (!shorter) continue;
    const tail = chunk.code.slice(statement.end);
    chunk.code = `${chunk.code.slice(0, statement.start)}${named.length > 0 ? `export{${named.map(spec).join(',')}};` : ''}${tail}${/[;}\s]$/.test(tail) || tail === '' ? '' : ';'}export const ${list}=[${listed.map((name) => local.get(name)!).join(',')}];`;
    chunk.exports = [...named.map(([name]) => name), list];
    changed.push(chunk.fileName);
    for (const { importer, text } of edits) {
      if (text === null) continue;
      importer.chunk.code = spliced(importer.chunk.code, [[importer.statement.start, importer.statement.end, text]]);
      changed.push(importer.chunk.fileName);
    }
  }
  return [...new Set(changed)];
}

/** A file of the build, as `renamedByContent` reads and changes it. */
export interface BuiltFile {
  fileName: string;
  /** A chunk's code, or a text asset's source (a page); null for an asset it doesn't read. */
  text: string | null;
  /** Whether its name is its content's hash, `NAME-HASH.js`: a chunk's. */
  readonly hashed: boolean;
}

const HASHED = /^(.*-)([A-Za-z0-9_-]{8})(\.js)$/;
const baseName = (fileName: string): string => fileName.slice(fileName.lastIndexOf('/') + 1);
const escaped = (s: string): string => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/**
 * Names anew each hashed file in `changed`, and each hashed file that names one of them by its file
 * name, directly or through others: its hash is over its code and the code of every hashed file it
 * names, directly or through others, with their old names. So two builds give a file the same
 * name only for the same bytes. Each file's text then says the new names. Changes `files` in
 * place and returns the old names with their new ones.
 */
export function renamedByContent(files: readonly BuiltFile[], changed: ReadonlySet<string>): Map<string, string> {
  const hashed = files.filter((f) => f.hashed);
  for (const f of hashed) {
    if (f.text === null || !HASHED.test(f.fileName)) throw new Error(`${f.fileName}: not a chunk named NAME-HASH.js (web/scripts/export-names.ts)`);
  }
  // What each hashed file names: the hashed files whose base name its code says.
  const names = new Map(hashed.map((f) => [f.fileName, hashed.filter((o) => o !== f && f.text!.includes(baseName(o.fileName)))] as const));
  const reach = (f: BuiltFile): BuiltFile[] => {
    const seen = new Set<BuiltFile>([f]);
    const todo = [f];
    while (todo.length > 0) for (const o of names.get(todo.pop()!.fileName)!) if (!seen.has(o) && seen.add(o)) todo.push(o);
    return [...seen].sort((a, b) => (a.fileName < b.fileName ? -1 : a.fileName > b.fileName ? 1 : 0));
  };
  const renames = new Map<string, string>();
  for (const f of hashed) {
    const reached = reach(f);
    if (!reached.some((o) => changed.has(o.fileName))) continue;
    const hash = createHash('sha256').update(f.fileName).update('\0');
    for (const o of reached) hash.update(o.fileName).update('\0').update(o.text!).update('\0');
    const [, head, , tail] = HASHED.exec(f.fileName)!;
    renames.set(f.fileName, `${head}${hash.digest('base64url').slice(0, 8)}${tail}`);
  }
  if (renames.size === 0) return renames;
  const old = new RegExp([...renames.keys()].map((n) => escaped(baseName(n))).join('|'), 'g');
  const to = new Map([...renames].map(([a, b]) => [baseName(a), baseName(b)]));
  for (const f of files) {
    if (f.text !== null) f.text = f.text.replace(old, (n) => to.get(n)!);
    f.fileName = renames.get(f.fileName) ?? f.fileName;
  }
  return renames;
}

/** The Vite plugin: `withLocalExportNames`, then `withExportsByPosition`, on the app's chunks, once
 * they are minified, and the files they changed named anew (`renamedByContent`). */
export function localExportNames(): Plugin {
  return {
    name: 'salsa-app-local-export-names',
    apply: 'build',
    enforce: 'post',
    generateBundle: {
      // After Vite's own, which writes the pages and the preload helper's lists of files.
      order: 'post',
      handler(options, bundle) {
        if (options.sourcemap) return;
        const chunks = Object.values(bundle).filter((c) => c.type === 'chunk');
        try {
          const before = new Map(chunks.map((c) => [c.fileName, c.code]));
          withLocalExportNames(chunks as unknown as ChunkCode[]);
          withExportsByPosition(chunks as unknown as ChunkCode[]);
          const changed = new Set(chunks.filter((c) => c.code !== before.get(c.fileName)).map((c) => c.fileName));
          const outputs = Object.values(bundle);
          const files: BuiltFile[] = outputs.map((o) => ({
            fileName: o.fileName,
            text: o.type === 'chunk' ? o.code : typeof o.source === 'string' && /\.(html|js|css)$/.test(o.fileName) ? o.source : null,
            hashed: o.type === 'chunk',
          }));
          const renames = renamedByContent(files, changed);
          if (renames.size === 0) return;
          const rename = (n: string): string => renames.get(n) ?? n;
          outputs.forEach((o, i) => {
            const f = files[i]!;
            if (o.type === 'chunk') {
              o.code = f.text!;
              o.imports = o.imports.map(rename);
              o.dynamicImports = o.dynamicImports.map(rename);
            } else if (f.text !== null) o.source = f.text;
            // Rolldown takes the new name from the file itself (its bundle's keys can't be set).
            if (f.fileName !== o.fileName) o.fileName = f.fileName;
          });
        } catch (e) {
          this.error((e as Error).message);
        }
      },
    },
  };
}
