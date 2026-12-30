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
//   text before its first `${…}` is (`kind.${kind}`): every key under it that ends as it does;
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
// key at all. So is one that a module holds as a value (in an object, a list, what a function
// returns) for a `t()` to take later, when the module imports the type `MessageKey`: its tables of
// keys are declared with it, and a key is then only ever handed on. (0.9 kB of app_js_kb: name the
// type, `satisfies Record<…, MessageKey>`, rather than `as const` alone.) A key named any other way
// (compared, in a `case`, under a prefix, by `has()`, or in a module without the type) keeps its
// name everywhere, so a number never meets code that reads the key as text.
// The build checks it again on the code it bundles (`numberedKeys`): any literal of a numbered key
// left after the calls are rewritten fails it.
//
// A numbered key whose message is that of a number already loaded where its modules run (en.ts's,
// or its own group's) takes that number, and its message isn't carried again: the catalogue has
// one message in five twice or more (`Cancel` eighteen times, `Name` nineteen), and nothing reads
// a number but for its message.
//
// The numbers follow the modules: a module's keys in its source's order, the modules by their
// files' names, so a view's calls say numbers that follow one another (`t(430)`, `t(431)`), which
// share their first digits, and a view's messages stand together in the list (0.4 kB of
// app_js_kb, gzipped, against the messages' own order).
//
// A numbered message's params are named at every call it has (`t('x.removed', { name })`), and in
// its text (`Removed {name}.`): the names were 1.3 kB of app_js_kb, gzipped. So where every call
// of a message writes its params as an object of exactly the message's placeholders, the build
// hands them by position (`positionalParams`): the text says `Removed {0}.`, and the call gives
// the one param as itself, `t(431, name)`, or several as a list in the message's order,
// `t(432, [name, target])` (a plural's `count` first, which chooses its form). `t()` reads either
// (messages/index.ts). A message one of whose calls gives its params another way (a variable, a
// spread, a param it has no placeholder for), or shares a call with a message that does
// (`t(c ? 'a.b' : 'a.c', { name })`), keeps its names everywhere.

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
  /** Whether it holds keys as values: it imports `MessageKey`. */
  readonly typed?: boolean;
  /** Its `t()` calls whose key has a literal, and those of the keys it holds as values, of which
   * nothing is known (none when left out). */
  readonly calls?: readonly KeyCall[];
}

/** A `t()` call, as its source writes it. */
export interface KeyCall {
  /** The string literals its key is: one, or each branch of a `c ? 'a.b' : 'a.c'`. */
  readonly keys: readonly string[];
  /** Whether its key is nothing but those literals. */
  readonly whole: boolean;
  /** Its params' names in the order written, when they are an object written in place of plain
   * names (none: `[]`); null for params given any other way. */
  readonly params: readonly string[] | null;
  /** Whether its params' values may be read in another order: none of them calls or assigns. */
  readonly plain: boolean;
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
  /** The modules that hold keys as values (`ModuleFacts.typed`). */
  readonly typed: ReadonlySet<string>;
  /** The modules outside the entry that several lazily loaded modules reach: of several groups. */
  readonly shared: ReadonlySet<string>;
  /** The keys the build writes as numbers (see `directKeys`), and each one's number. Keys of the
   * same message share it, when it is en.ts's or the group's of each (see `splitCatalogue`). */
  readonly ids: ReadonlyMap<string, number>;
  /** Every `t()` call of the modules the entry loads, at once or lazily. */
  readonly calls: readonly KeyCall[];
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

/** Whether the template `node` can make `key`: its texts, in their order, with something between. */
function madeBy(node: Node, key: string): boolean {
  const texts = (node['quasis'] as Array<{ value: { raw: string } }>).map((q) => q.value.raw.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  return new RegExp(`^${texts.join('.*')}$`).test(key);
}

/** What one module's source says: its imports (as written) and the keys it names. Throws on a key
 * it can't tell (see the top of this file), with the file's name and line. */
export function moduleFacts(file: string, source: string, keys: readonly string[]): { imports: string[]; dynamic: string[]; keys: Set<string>; direct: Set<string>; typed: boolean; calls: KeyCall[] } {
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
  const calls: KeyCall[] = [];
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
  const typed = TYPED.test(source);
  const asText = new Set<Node>();
  const visit = (node: Node) => {
    if (TYPE_NODES.has(node.type)) return;
    for (const l of textLiterals(node)) asText.add(l);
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
        if (typeof node['value'] === 'string') {
          const held = typed && !directNodes.has(node) && !asText.has(node);
          literal(node['value'], held || directNodes.has(node));
          // A `t()` that isn't here takes it, with params no one can tell: its message keeps their names.
          if (held && known.has(node['value'])) calls.push({ keys: [node['value']], whole: false, params: null, plain: false });
        }
        return;
      case 'TemplateLiteral': {
        const head = templateHead(node);
        if (KEY_HEAD.test(head)) for (const k of under(head, keys)) if (madeBy(node, k)) name(k, false);
        break;
      }
      case 'CallExpression': {
        const callee = calleeName(node);
        if (callee === 't') {
          const literals = directLiterals(node);
          for (const l of literals) directNodes.add(l);
          if (literals.length > 0) calls.push({ keys: literals.map((l) => l['value'] as string), whole: wholeKey(node), ...paramsOf(node) });
        }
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
  return { imports, dynamic, keys: named, direct: new Set([...named].filter((k) => !other.has(k))), typed, calls };
}

/** Whether a module holds keys as values: it imports their type. */
const TYPED = /\bimport\s[^;]*\bMessageKey\b[^;]*\bfrom\b/;

/** The literals of `node` read as text, whatever a module's keys are: what is compared, a property's
 * name, what a method or `has()` is given. */
function textLiterals(node: Node): Node[] {
  const fields = { BinaryExpression: ['left', 'right'], SwitchCase: ['test'], Property: ['key'], MemberExpression: ['property'], JSXAttribute: ['value'] }[node.type] ?? (node.type === 'CallExpression' && (calleeName(node) ?? 'has') === 'has' ? ['arguments'] : []);
  return fields
    .flatMap((field) => node[field] as unknown)
    .map(unwrap)
    .filter((value): value is Node => isNode(value) && value.type === 'Literal');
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

/** Whether a `t()` call's key is nothing but string literals (`directLiterals`' own). */
function wholeKey(call: Node): boolean {
  const whole = (value: unknown): boolean => {
    const node = unwrap(value);
    if (!isNode(node)) return false;
    if (node.type === 'ConditionalExpression') return whole(node['consequent']) && whole(node['alternate']);
    return node.type === 'Literal' && typeof node['value'] === 'string';
  };
  return whole((call['arguments'] as unknown[])[0]);
}

// What a value that neither calls nor assigns is made of: reading two of them in the other order
// gives each the same.
const PLAIN = new Set(['Identifier', 'Literal', 'TemplateLiteral', 'TemplateElement', 'MemberExpression', 'ChainExpression', 'UnaryExpression', 'BinaryExpression', 'LogicalExpression', 'ConditionalExpression', 'ParenthesizedExpression', 'TSAsExpression', 'TSNonNullExpression', 'TSSatisfiesExpression', 'ThisExpression']);

function isPlain(node: unknown): boolean {
  if (Array.isArray(node)) return node.every(isPlain);
  if (!isNode(node)) return true;
  if (!PLAIN.has(node.type) || (node.type === 'UnaryExpression' && node['operator'] === 'delete')) return false;
  return Object.entries(node).every(([field, value]) => TYPE_FIELDS.has(field) || typeof value !== 'object' || isPlain(value));
}

/** The properties of a `t()` call's params when they are an object written in place, each a plain
 * name with its value (`{ name, target: t.name }`); null for anything else, and `[]` for none. */
function paramProperties(call: Node): Array<{ readonly name: string; readonly value: Node }> | null {
  const args = call['arguments'] as unknown[];
  if (args.length === 1) return [];
  const params = unwrap(args[1]);
  if (args.length !== 2 || !isNode(params) || params.type !== 'ObjectExpression') return null;
  const out: Array<{ name: string; value: Node }> = [];
  for (const p of params['properties'] as Node[]) {
    const key = p['key'];
    if (p.type !== 'Property' || p['computed'] === true || p['kind'] !== 'init' || p['method'] === true || !isNode(key) || !isNode(p['value'])) return null;
    const name = key.type === 'Identifier' ? (key['name'] as string) : key.type === 'Literal' && typeof key['value'] === 'string' ? key['value'] : null;
    if (name === null || out.some((o) => o.name === name)) return null;
    out.push({ name, value: p['value'] });
  }
  return out;
}

function paramsOf(call: Node): { params: string[] | null; plain: boolean } {
  const properties = paramProperties(call);
  return { params: properties?.map((p) => p.name) ?? null, plain: properties?.every((p) => isPlain(p.value)) ?? false };
}

const PLACEHOLDER = /\{([a-z][a-z0-9_]*)\}/g;

/**
 * The numbered messages whose params the build hands by position, by their numbers: each one's
 * placeholders in the order its calls give them (see the top of this file). `message` says a
 * key's message, a string or its `{one, other}`.
 *
 * A message is one of them when each call of a key of its number is whole (its key nothing but
 * numbered keys' literals), writes its params in place under exactly the message's placeholders'
 * names, and every key of the call has them in one order. The order is the one most of its calls
 * write (the first, of as many), a plural's `count` first; a call that writes another has its
 * values moved, so its message is one only when they are plain (`isPlain`).
 */
export function positionalParams(calls: readonly KeyCall[], ids: ReadonlyMap<string, number>, message: (key: string) => string | { readonly one: string; readonly other: string }): Map<number, readonly string[]> {
  const placeholders = new Map<number, { names: string[]; plural: boolean }>();
  for (const [key, id] of ids) {
    if (placeholders.has(id)) continue;
    const m = message(key);
    const text = typeof m === 'string' ? m : `${m.one}${m.other}`;
    placeholders.set(id, { names: [...new Set([...text.matchAll(PLACEHOLDER)].map((p) => p[1]!))].sort(), plural: typeof m !== 'string' });
  }
  const loose = new Set<number>();
  const numbered = (call: KeyCall): number[] => call.keys.flatMap((k) => ids.get(k) ?? []);
  // A call that can't give its params by position: its messages keep their names.
  const own = (call: KeyCall): boolean =>
    call.whole && call.params !== null && call.keys.every((k) => ids.has(k)) && numbered(call).every((id) => JSON.stringify([...call.params!].sort()) === JSON.stringify(placeholders.get(id)!.names));
  for (const call of calls) if (!own(call)) for (const id of numbered(call)) loose.add(id);
  for (const [id, { names, plural }] of placeholders) if (plural && !names.includes('count')) loose.add(id);
  const countFirst = (names: readonly string[], plural: boolean): string[] => (plural ? ['count', ...names.filter((n) => n !== 'count')] : [...names]);
  for (;;) {
    // Each message's order: the one most of its calls write.
    const written = new Map<number, Map<string, number>>();
    for (const call of calls) {
      const of = numbered(call);
      if (of.some((id) => loose.has(id))) continue;
      for (const id of of) {
        const order = JSON.stringify(countFirst(call.params!, placeholders.get(id)!.plural));
        const counts = written.get(id) ?? new Map<string, number>();
        written.set(id, counts.set(order, (counts.get(order) ?? 0) + 1));
      }
    }
    const orderOf = (id: number): string => [...written.get(id)!].reduce((best, next) => (next[1] > best[1] ? next : best))[0];
    let changed = false;
    for (const call of calls) {
      const of = numbered(call);
      if (of.length === 0 || of.some((id) => loose.has(id))) continue;
      const orders = new Set(of.map(orderOf));
      if (orders.size === 1 && (call.plain || [...orders][0] === JSON.stringify(call.params))) continue;
      for (const id of of) loose.add(id);
      changed = true;
    }
    if (changed) continue;
    const out = new Map<number, readonly string[]>();
    for (const id of written.keys()) {
      const order = JSON.parse(orderOf(id)) as string[];
      if (order.length > 0) out.set(id, order);
    }
    return out;
  }
}

/**
 * `code` (one module's JavaScript, as the build bundles it) with each key of `ids` that a `t()` is
 * called with written as its number, and in a module that holds keys as values (`typed`) each it
 * holds. Throws, with the file and line, on a literal of a numbered key anywhere else: the split
 * found it named only so, and a number there would be wrong.
 *
 * With `positional` (`positionalParams`' answer), a call of its messages gives its params by
 * position: the one as itself, several as a list in the message's order. Throws on a call of one
 * that can't (its key not whole, its params not the message's own, written in place): the
 * message's text has no names left for it.
 */
export function numberedKeys(file: string, code: string, ids: ReadonlyMap<string, number>, positional: ReadonlyMap<number, readonly string[]> = new Map(), typed = false): string {
  const parsed = parseSync(file, code);
  if (parsed.errors.length > 0) throw new Error(`${file}: ${parsed.errors[0]!.message} (web/scripts/catalogue-split.ts)`);
  // Each edit's text is made once those inside it are (`render`): a param may hold a t() call.
  const edits: Array<[number, number, () => string]> = [];
  const render = (from: number, to: number, but?: unknown): string => {
    const inside = edits.filter((edit) => edit !== but && edit[0] >= from && edit[1] <= to);
    const outer = inside.filter(([start, end]) => !inside.some(([s, e]) => s <= start && e >= end && e - s > end - start)).sort((a, b) => a[0] - b[0]);
    let out = '';
    let at = from;
    for (const [start, end, text] of outer) {
      out += code.slice(at, start) + text();
      at = end;
    }
    return out + code.slice(at, to);
  };
  const direct = new Set<Node>();
  const asText = new Set<Node>();
  const lineOf = (node: Node) => code.slice(0, node['start'] as number).split('\n').length;
  const byPosition = (call: Node, literals: readonly Node[]) => {
    const numbers = literals.flatMap((l) => ids.get(l['value'] as string) ?? []);
    const orders = numbers.flatMap((id) => (positional.has(id) ? [JSON.stringify(positional.get(id))] : []));
    if (orders.length === 0) return;
    const properties = paramProperties(call);
    const order = JSON.parse(orders[0]!) as string[];
    if (orders.length !== literals.length || new Set(orders).size !== 1 || !wholeKey(call) || properties === null || JSON.stringify(properties.map((p) => p.name).sort()) !== JSON.stringify([...order].sort())) {
      throw new Error(`${file}:${lineOf(call)}: this t() call's message takes its params by position in the build, and the call can't give them so (web/scripts/catalogue-split.ts)`);
    }
    const values = order.map((name) => properties.find((p) => p.name === name)!.value);
    const params = (call['arguments'] as Node[])[1]!;
    const edit: [number, number, () => string] = [
      params['start'] as number,
      params['end'] as number,
      () => {
        const texts = values.map((value) => render(value['start'] as number, value['end'] as number, edit));
        return texts.length === 1 ? texts[0]! : `[${texts.join(', ')}]`;
      },
    ];
    edits.push(edit);
  };
  const visit = (node: Node) => {
    if (node.type === 'CallExpression' && calleeName(node) === 't') {
      const literals = directLiterals(node);
      for (const l of literals) direct.add(l);
      if (positional.size > 0 && literals.length > 0) byPosition(node, literals);
    }
    for (const l of textLiterals(node)) asText.add(l);
    if (node.type === 'Literal' && typeof node['value'] === 'string') {
      const id = ids.get(node['value']);
      if (id !== undefined) {
        if (!direct.has(node) && (!typed || asText.has(node))) {
          const line = code.slice(0, node['start'] as number).split('\n').length;
          throw new Error(`${file}:${line}: the key ${node['value']} is a number in the build, but this literal isn't the key of a t() call (web/scripts/catalogue-split.ts)`);
        }
        edits.push([node['start'] as number, node['end'] as number, () => String(id)]);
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
  return edits.length === 0 ? code : render(0, code.length);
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
  // In the order the modules name them: a module's keys as its source has them, the modules by
  // their files' names (see the top of this file).
  const inUse = [...new Set([...reached].sort().flatMap((file) => [...facts.get(file)!.keys]))];
  let next = 0;
  const number = (range: string, of: ReadonlySet<string>, numberOf: Map<string, number>) => {
    const first = next;
    for (const k of inUse) {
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
  const typed = new Set([...reached].filter((file) => facts.get(file)!.typed === true));
  const calls = [...reached].sort().flatMap((file) => facts.get(file)!.calls ?? []);
  return { core, groups, modules, reached, typed, shared, ids, ranges, calls };
}

/** Resolves a relative import of `from` to a file of `files`, or null for a package's (by its name,
 * or a source of web/packages). Throws on
 * a relative import of no file: the split would miss what it loads. */
function resolve(from: string, spec: string, files: ReadonlySet<string>): string | null {
  if (!spec.startsWith('.')) return null;
  const base = path.resolve(path.dirname(from), spec.split('?')[0]!);
  for (const candidate of [base, `${base}.ts`, `${base}.tsx`, path.join(base, 'index.ts'), path.join(base, 'index.tsx')]) {
    if (files.has(candidate)) return candidate;
  }
  if (/\.(css|svg|png|json|wasm)$/.test(base) || base.includes(`${path.sep}web${path.sep}packages${path.sep}`)) return null;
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
    facts.set(file, { imports, dynamic, keys: f.keys, direct: f.direct, typed: f.typed, calls: f.calls });
  }
  return splitCatalogue(facts, entries, entryAlso, keys, messageOf);
}
