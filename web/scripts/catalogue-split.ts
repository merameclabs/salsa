// The app's words load with the views that use them.
//
// The catalogue (app/src/messages/en.ts) was one module in the chunk a first paint loads, a third
// of app_entry_js_kb: every message of every view, an admin page's too, paid for in the budget a
// person feels. The source keeps one catalogue, as the lint, the tests and `vite dev` read it, and
// an agent adds a message where it always did. The app's build splits it, from the source's own
// graph:
//
// - The entry's modules are what index.html and frame.html load statically (their static imports,
//   followed), and every module the bundler groups into the chunk the entry loads (the design
//   system's, `entryAlso`), with what those import. Their keys, and every key no module names,
//   stay in en.ts, which the entry loads.
// - A lazily loaded view is a module the source imports with `import()`. A module outside the
//   entry belongs to the set of those it is statically reachable from: its group. A group's words
//   are the keys its modules name that en.ts doesn't keep. A key several groups name is the words
//   of the group of all their lazily loaded modules when that group has modules, whose chunk each
//   of them loads, and else en.ts's: it was in each group's words, 1.4 k characters carried twice.
//   (The app's build counts the modules several
//   groups share as the entry's, so their keys are en.ts's: vite.app.config.ts.)
// - Each module of a group imports its groups' words first (its own, and that of a key it shares),
//   each a module of their own that adds them to the catalogue (catalogue-tree.ts). So the bundler puts the words in the chunk of the
//   modules that use them, and they are there before any of those modules runs: before a view
//   that shows them is drawn, and before a module's own top-level `t()`.
//
// Which keys a module names, from its syntax (type positions aren't code, and are skipped):
// - a string literal that is a key: that key;
// - a string literal that is a key's prefix ending in `.` (`'kind.' + kind`), or a template whose
//   text before its first `${…}` is (`kind.${kind}`): every key under it;
// - `codeText(PREFIX, code)` (messages/index.ts): every key under `PREFIX.`.
// A key built in any other way can't be told, so a `t()` or `has()` whose key is a template
// without such a head, or a `codeText` whose prefix isn't a literal, fails the build: write the
// key's head as a literal. A key no module names stays in en.ts, so what this misses costs the
// entry bytes, never a view its words.
//
// The keys spelled out were a quarter of the words and of the calls, gzipped.
// So a key that every module names only as the
// literal `t()` is called with (`t('nav.home')`, `t(c ? 'a.b' : 'a.c')`) is a number in the build:
// the call is `t(12)`, and the catalogue carries its message in a list, by its position, with no
// key at all. A key named any other way (in an object, a list, a `case`, under a prefix, by
// `has()`) keeps its name everywhere, so a number never meets code that reads the key as text.
// The build checks it again on the code it bundles (`numberedKeys`): any literal of a numbered key
// left after the calls are rewritten fails it.
//
// A numbered key whose message is that of a number already loaded where its modules run (en.ts's,
// or its own group's) takes that number, and its message isn't carried again: the catalogue has
// one message in five twice or more (`Cancel` eighteen times, `Name` nineteen), and nothing reads
// a number but for its message.

import { readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';

import { parseSync } from 'vite';

/** A module's static imports, dynamic imports (both as files, resolved) and the keys it names;
 * `direct`, those of them it names only as a key `t()` is called with (none when left out). */
export interface ModuleFacts {
  readonly imports: readonly string[];
  readonly dynamic: readonly string[];
  readonly keys: ReadonlySet<string>;
  readonly direct?: ReadonlySet<string>;
}

export interface Split {
  /** The keys en.ts keeps: the entry's, and those no module names. */
  readonly core: ReadonlySet<string>;
  /** Each group's id (its lazily loaded modules, `+` between) and its words. Only groups with words. */
  readonly groups: ReadonlyMap<string, ReadonlySet<string>>;
  /** Each module (a file) that imports groups' words, and those groups' ids: its own group's, and
   * that of a key it shares with other groups' modules (see `splitCatalogue`). */
  readonly modules: ReadonlyMap<string, readonly string[]>;
  /** Every module the entry loads, at once or lazily: what the split has read. */
  readonly reached: ReadonlySet<string>;
  /** The modules outside the entry that several lazily loaded modules reach: of several groups. */
  readonly shared: ReadonlySet<string>;
  /** The keys the build writes as numbers (see `directKeys`), and each one's number. Keys of the
   * same message share it, when it is en.ts's or the group's of each (see `splitCatalogue`). */
  readonly ids: ReadonlyMap<string, number>;
  /** The numbers en.ts adds as a list (`''`), and each group's: `[first, after the last]`. Each
   * key's number is in its own (a key several groups name is in one group's words, or en.ts's), or
   * in en.ts's, whose message is the key's. */
  readonly ranges: ReadonlyMap<string, readonly [number, number]>;
}

// Where a type is, which no code runs: skipped.
const TYPE_FIELDS = new Set(['typeAnnotation', 'typeArguments', 'typeParameters', 'returnType', 'superTypeArguments']);
const TYPE_NODES = new Set(['TSTypeAliasDeclaration', 'TSInterfaceDeclaration', 'TSDeclareFunction', 'TSModuleDeclaration', 'TSImportType']);
// A key's first part and its dot: the head of a key built from parts.
const KEY_HEAD = /^[a-z][a-z0-9-]*\./;

type Node = { readonly type: string; readonly [field: string]: unknown };

function isNode(value: unknown): value is Node {
  return typeof value === 'object' && value !== null && typeof (value as { type?: unknown }).type === 'string';
}

/** Every key of `keys` under `prefix` (a string prefix). */
function under(prefix: string, keys: readonly string[]): string[] {
  return keys.filter((k) => k.startsWith(prefix));
}

function calleeName(node: Node): string | null {
  const callee = node['callee'];
  return isNode(callee) && callee.type === 'Identifier' ? (callee['name'] as string) : null;
}

/** `node` without its type wrappers (`x as T`, `x!`, `x satisfies T`). */
function unwrap(node: unknown): unknown {
  while (isNode(node) && (node.type === 'TSAsExpression' || node.type === 'TSNonNullExpression' || node.type === 'TSSatisfiesExpression' || node.type === 'ParenthesizedExpression')) {
    node = node['expression'];
  }
  return node;
}

function templateHead(node: Node): string {
  const quasis = node['quasis'] as Array<{ value: { cooked: string | null; raw: string } }>;
  return quasis[0]?.value.cooked ?? quasis[0]?.value.raw ?? '';
}

/** What one module's source says: its imports (as written) and the keys it names. Throws on a key
 * it can't tell (see the top of this file), with the file's name and line. */
export function moduleFacts(file: string, source: string, keys: readonly string[]): { imports: string[]; dynamic: string[]; keys: Set<string>; direct: Set<string> } {
  const known = new Set(keys);
  const parsed = parseSync(file, source);
  if (parsed.errors.length > 0) throw new Error(`${file}: ${parsed.errors[0]!.message} (web/scripts/catalogue-split.ts)`);
  const ast = parsed.program as unknown as Node;
  const imports: string[] = [];
  const dynamic: string[] = [];
  const named = new Set<string>();
  // The keys named another way than as the literal t() is called with, and those literals.
  const other = new Set<string>();
  const directNodes = new Set<Node>();
  const where = (node: Node) => {
    const start = typeof node['start'] === 'number' ? node['start'] : 0;
    return `${file}:${source.slice(0, start).split('\n').length}`;
  };
  const name = (key: string, direct: boolean) => {
    named.add(key);
    if (!direct) other.add(key);
  };
  const literal = (value: string, direct: boolean) => {
    if (known.has(value)) name(value, direct);
    if (value.endsWith('.') && KEY_HEAD.test(value)) for (const k of under(value, keys)) name(k, false);
  };
  const visit = (node: Node) => {
    if (TYPE_NODES.has(node.type)) return;
    switch (node.type) {
      case 'ImportDeclaration':
        if (node['importKind'] !== 'type') imports.push((node['source'] as { value: string }).value);
        return;
      case 'ExportNamedDeclaration':
      case 'ExportAllDeclaration':
        if (isNode(node['source']) && node['exportKind'] !== 'type') imports.push((node['source'] as unknown as { value: string }).value);
        break;
      case 'ImportExpression': {
        const spec = unwrap(node['source']);
        if (isNode(spec) && spec.type === 'Literal' && typeof spec['value'] === 'string') dynamic.push(spec['value']);
        else throw new Error(`${where(node)}: an import() of no literal path: the catalogue's split can't tell which module it loads (web/scripts/catalogue-split.ts)`);
        return;
      }
      case 'Literal':
        if (typeof node['value'] === 'string') literal(node['value'], directNodes.has(node));
        return;
      case 'TemplateLiteral': {
        const head = templateHead(node);
        if (KEY_HEAD.test(head)) for (const k of under(head, keys)) name(k, false);
        break;
      }
      case 'CallExpression': {
        const callee = calleeName(node);
        if (callee === 't') for (const l of directLiterals(node)) directNodes.add(l);
        const first = unwrap((node['arguments'] as unknown[])[0]);
        if ((callee === 't' || callee === 'has') && isNode(first) && first.type === 'TemplateLiteral' && !KEY_HEAD.test(templateHead(first))) {
          throw new Error(`${where(node)}: ${callee}() of a key built with no literal head (\`${templateHead(first)}\${…}\`): write the key's first part and its dot as text, so the catalogue's split can tell who uses it (web/scripts/catalogue-split.ts)`);
        }
        if (callee === 'codeText') {
          if (isNode(first) && first.type === 'Literal' && typeof first['value'] === 'string') {
            for (const k of under(`${first['value']}.`, keys)) name(k, false);
          } else {
            throw new Error(`${where(node)}: codeText() of a prefix that isn't a literal: the catalogue's split can't tell its keys (web/scripts/catalogue-split.ts)`);
          }
        }
        break;
      }
    }
    for (const [field, value] of Object.entries(node)) {
      if (TYPE_FIELDS.has(field)) continue;
      if (Array.isArray(value)) {
        for (const item of value) if (isNode(item)) visit(item);
      } else if (isNode(value)) {
        visit(value);
      }
    }
  };
  visit(ast);
  return { imports, dynamic, keys: named, direct: new Set([...named].filter((k) => !other.has(k))) };
}

/** The string literals a call of `t` takes as its key: its first argument, or each branch of a
 * `c ? 'a.b' : 'a.c'` there (type wrappers and parentheses aside). */
function directLiterals(call: Node): Node[] {
  const out: Node[] = [];
  const take = (value: unknown) => {
    const node = unwrap(value);
    if (!isNode(node)) return;
    if (node.type === 'Literal' && typeof node['value'] === 'string') out.push(node);
    else if (node.type === 'ConditionalExpression') {
      take(node['consequent']);
      take(node['alternate']);
    }
  };
  take((call['arguments'] as unknown[])[0]);
  return out;
}

/**
 * `code` (one module's JavaScript, as the build bundles it) with each key of `ids` that a `t()` is
 * called with written as its number. Throws, with the file and line, on a literal of a numbered
 * key anywhere else: the split found it named only so, and a number there would be wrong.
 */
export function numberedKeys(file: string, code: string, ids: ReadonlyMap<string, number>): string {
  const parsed = parseSync(file, code);
  if (parsed.errors.length > 0) throw new Error(`${file}: ${parsed.errors[0]!.message} (web/scripts/catalogue-split.ts)`);
  const edits: Array<[number, number, string]> = [];
  const direct = new Set<Node>();
  const visit = (node: Node) => {
    if (node.type === 'CallExpression' && calleeName(node) === 't') for (const l of directLiterals(node)) direct.add(l);
    if (node.type === 'Literal' && typeof node['value'] === 'string') {
      const id = ids.get(node['value']);
      if (id !== undefined) {
        if (!direct.has(node)) {
          const line = code.slice(0, node['start'] as number).split('\n').length;
          throw new Error(`${file}:${line}: the key ${node['value']} is a number in the build, but this literal isn't the key of a t() call (web/scripts/catalogue-split.ts)`);
        }
        edits.push([node['start'] as number, node['end'] as number, String(id)]);
      }
      return;
    }
    for (const value of Object.values(node)) {
      if (Array.isArray(value)) {
        for (const item of value) if (isNode(item)) visit(item);
      } else if (isNode(value)) {
        visit(value);
      }
    }
  };
  visit(parsed.program as unknown as Node);
  let out = code;
  for (const [start, end, text] of edits.sort((a, b) => b[0] - a[0])) out = out.slice(0, start) + text + out.slice(end);
  return out;
}

/** The split, from each module's facts (imports resolved to files of `facts`), the entry's files,
 * and which other files the entry loads (the bundler's group for them). `messageOf` says each
 * key's message (as text), so that the keys of one message share a number; without it none do. */
export function splitCatalogue(
  facts: ReadonlyMap<string, ModuleFacts>,
  entries: readonly string[],
  entryAlso: (file: string) => boolean,
  keys: readonly string[],
  messageOf?: (key: string) => string,
): Split {
  const closure = (from: Iterable<string>): Set<string> => {
    const seen = new Set<string>();
    const todo = [...from];
    while (todo.length > 0) {
      const file = todo.pop()!;
      if (seen.has(file)) continue;
      const f = facts.get(file);
      if (f === undefined) continue;
      seen.add(file);
      todo.push(...f.imports);
    }
    return seen;
  };
  const entry = closure([...entries, ...[...facts.keys()].filter(entryAlso)]);
  // Every module a lazy import reaches, from the entry and from each lazily loaded module.
  const lazy = new Set<string>();
  const reached = new Set(entry);
  let todo = [...entry];
  while (todo.length > 0) {
    const next: string[] = [];
    for (const file of todo) {
      for (const d of facts.get(file)?.dynamic ?? []) {
        if (!facts.has(d)) continue;
        lazy.add(d);
        for (const m of closure([d])) {
          if (!reached.has(m)) {
            reached.add(m);
            next.push(m);
          }
        }
      }
    }
    todo = next;
  }
  const groupOf = new Map<string, string[]>();
  for (const root of [...lazy].sort()) {
    for (const m of closure([root])) {
      if (entry.has(m)) continue;
      groupOf.set(m, [...(groupOf.get(m) ?? []), root]);
    }
  }
  const named = new Set<string>();
  for (const file of reached) for (const k of facts.get(file)!.keys) named.add(k);
  const core = new Set<string>(keys.filter((k) => !named.has(k)));
  for (const file of entry) for (const k of facts.get(file)!.keys) core.add(k);
  // Each key's groups: those of the modules that name it.
  const namedBy = new Map<string, Set<string>>();
  for (const [file, roots] of groupOf) {
    for (const k of facts.get(file)!.keys) if (!core.has(k)) namedBy.set(k, (namedBy.get(k) ?? new Set()).add(roots.join('+')));
  }
  // A key several groups name is the words of the group of every lazily loaded module of theirs,
  // when modules of that group exist: the bundler puts those in the chunk each of them loads, and
  // the key is carried once. Else it is en.ts's, which each of them loads too.
  const rootsOf = new Map([...groupOf.values()].map((roots) => [roots.join('+'), roots]));
  const home = new Map<string, string>();
  for (const [k, by] of namedBy) {
    const shared = [...new Set([...by].flatMap((id) => rootsOf.get(id)!))].sort().join('+');
    if (rootsOf.has(shared)) home.set(k, shared);
    else core.add(k);
  }
  const groups = new Map<string, Set<string>>();
  const modules = new Map<string, string[]>();
  for (const file of groupOf.keys()) {
    const words = [...facts.get(file)!.keys].filter((k) => !core.has(k));
    if (words.length === 0) continue;
    const imports = new Set<string>();
    for (const k of words) {
      const where = home.get(k)!;
      imports.add(where);
      groups.set(where, (groups.get(where) ?? new Set<string>()).add(k));
    }
    modules.set(file, [...imports].sort());
  }
  // The numbered keys: named, and by every module that names one only as a t() call's key.
  const numbered = new Set(named);
  for (const file of reached) {
    const f = facts.get(file)!;
    for (const k of f.keys) if (f.direct?.has(k) !== true) numbered.delete(k);
  }
  // en.ts's first, then each group's (in the groups' order): a key is in one group's words. A
  // key takes the number of its message when en.ts's list or its group's has it already.
  const ids = new Map<string, number>();
  const ranges = new Map<string, readonly [number, number]>();
  let next = 0;
  const number = (range: string, of: ReadonlySet<string>, numberOf: Map<string, number>) => {
    const first = next;
    for (const k of keys) {
      if (!numbered.has(k) || ids.has(k) || !of.has(k)) continue;
      const message = messageOf?.(k);
      const same = message === undefined ? undefined : numberOf.get(message);
      if (same !== undefined) {
        ids.set(k, same);
        continue;
      }
      if (message !== undefined) numberOf.set(message, next);
      ids.set(k, next++);
    }
    ranges.set(range, [first, next]);
  };
  const coreNumbers = new Map<string, number>();
  number('', core, coreNumbers);
  for (const [id, words] of [...groups].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) number(id, words, new Map(coreNumbers));
  const shared = new Set([...groupOf].filter(([, roots]) => roots.length > 1).map(([file]) => file));
  return { core, groups, modules, reached, shared, ids, ranges };
}

/** Resolves a relative import of `from` to a file of `files`, or null for a package's. Throws on
 * a relative import of no file: the split would miss what it loads. */
function resolve(from: string, spec: string, files: ReadonlySet<string>): string | null {
  if (!spec.startsWith('.')) return null;
  const base = path.resolve(path.dirname(from), spec.split('?')[0]!);
  for (const candidate of [base, `${base}.ts`, `${base}.tsx`, path.join(base, 'index.ts'), path.join(base, 'index.tsx')]) {
    if (files.has(candidate)) return candidate;
  }
  if (/\.(css|svg|png|json|wasm)$/.test(base)) return null;
  throw new Error(`${from}: imports ${spec}, which is no module of the app (web/scripts/catalogue-split.ts)`);
}

function sources(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const file = path.join(dir, name);
    if (statSync(file).isDirectory()) sources(file, out);
    else if (/\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) && !name.endsWith('.d.ts')) out.push(file);
  }
  return out;
}

/** The modules of the app under `srcDir` (app/src) that `entries` import statically, themselves
 * included, followed through the app's own modules (the catalogue's, messages/, aside). */
export function staticModules(srcDir: string, entries: readonly string[]): Set<string> {
  const all = new Set(sources(srcDir));
  const seen = new Set<string>();
  const todo = [...entries];
  while (todo.length > 0) {
    const file = todo.pop()!;
    if (seen.has(file)) continue;
    seen.add(file);
    for (const spec of moduleFacts(file, readFileSync(file, 'utf8'), []).imports) {
      const m = resolve(file, spec, all);
      if (m !== null && !m.startsWith(path.join(srcDir, 'messages') + path.sep)) todo.push(m);
    }
  }
  return seen;
}

/** The split of the app under `srcDir` (app/src): its modules but the catalogue's own
 * (messages/), whose en.ts names every key. */
export function splitApp(srcDir: string, entries: readonly string[], entryAlso: (file: string) => boolean, keys: readonly string[], messageOf?: (key: string) => string): Split {
  const messages = path.join(srcDir, 'messages') + path.sep;
  const files = sources(srcDir).filter((f) => !f.startsWith(messages));
  const all = new Set([...sources(srcDir)]);
  const facts = new Map<string, ModuleFacts>();
  for (const file of files) {
    const f = moduleFacts(file, readFileSync(file, 'utf8'), keys);
    const imports = f.imports.map((s) => resolve(file, s, all)).filter((m): m is string => m !== null);
    const dynamic = f.dynamic.map((s) => resolve(file, s, all)).filter((m): m is string => m !== null);
    facts.set(file, { imports, dynamic, keys: f.keys, direct: f.direct });
  }
  return splitCatalogue(facts, entries, entryAlso, keys, messageOf);
}
