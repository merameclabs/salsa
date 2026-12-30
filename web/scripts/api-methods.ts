// @salsa/api's `Api` (api.ts, generated) has a method for every operation of the API, and the
// app calls most of them, but not an agent's own (its sessions, jobs and files, signed with DPoP)
// nor a few others: app/src/api-left-out.ts lists them. A class's methods aren't tree-shaken, so
// the app's build writes the module again without those (0.35 kB of app_js_kb and of the entry,
// gzipped). The app's `api` is typed without them, so
// tsc says when a view calls one. The package itself keeps them all, for an agent's or an
// embedder's code: this is the app's bundle only.
//
// Each method also names its operation to the transport (`operation: "target_list"`), for a
// transport of an agent's or an embedder's that signs or routes by it. The app's only transport is
// @salsa/api's own (`createApi`, packages/api/src/index.ts), which never reads it, so the app's build
// leaves the names out too (0.5 kB of app_js_kb, gzipped).
// A build whose index.ts reads `operation` fails: the names would be needed then.
//
// What is left of each method, its name, signature and call, is then a line of one string, which
// the class makes its methods from as it loads (`apiAsTable`): the same request to the transport,
// key for key, as the generated method's, which api-methods.test.ts checks for every method (0.32 kB
// of app_js_kb and of the entry, gzipped). A method the
// line can't say fails the build.

//
// Last, a method's name. A minifier keeps a property's name, and each method's was said where the
// table defines it and at each of its calls (`api.adminTargetGroupMove(…)`): 0.7 kB of app_js_kb,
// gzipped. So the build names a method by a letter or two (`shortNames`), in the table and at its
// calls, when the name is nothing else anywhere in what the build bundles of Salsa's own sources:
// every place that says it is a call's `x.NAME` (`nameUses`). A name that is anything else there
// keeps it: a word of a string or of a type, a variable, a key of an object, a property of
// another class. So does a method the app tells by its name as it runs (app/src/api-by-name.ts,
// the plugin's `named`). A bundle in which a short method's own name is still a word fails the
// build: something says it that the build didn't read.

import { readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { parseSync, type Plugin } from 'vite';

/**
 * api.ts without the `Api` methods named in `names`: each one's line of documentation, its
 * signature and its body, to the first line that is `  }` after it, and the blank line after that.
 * Throws on a name that isn't one method's: a generator that writes them differently must be
 * looked at, and a method taken off the list stays.
 */
export function apiWithoutMethods(code: string, names: readonly string[]): string {
  let out = code;
  for (const name of names) {
    const starts = [...out.matchAll(new RegExp(`^(?:  /\\*\\*[^\\n]*\\*/\\n)?  ${name}\\(`, 'gm'))];
    if (starts.length !== 1) {
      throw new Error(`@salsa/api's api.ts has ${starts.length} methods named ${name}, not one (web/scripts/api-methods.ts)`);
    }
    const start = starts[0]!.index;
    const end = out.indexOf('\n  }\n', start);
    if (end === -1) throw new Error(`@salsa/api's ${name} has no end (web/scripts/api-methods.ts)`);
    // The blank line after it goes too.
    const after = end + '\n  }\n'.length;
    out = out.slice(0, start) + out.slice(out[after] === '\n' ? after + 1 : after);
  }
  return out;
}

const OPERATION_ID = /^ {6}operation: "[a-z0-9_]+",\n/gm;

/** api.ts without the operations' ids its methods hand the transport (each `operation: "…",` line).
 * Throws when it has none: a generator that writes them differently must be looked at. */
export function apiWithoutOperationIds(code: string): string {
  const found = code.match(OPERATION_ID)?.length ?? 0;
  if (found === 0) throw new Error("@salsa/api's api.ts names no operation as `      operation: \"…\",` (web/scripts/api-methods.ts)");
  return code.replace(OPERATION_ID, '');
}

/** A method's parameters after its path's, by the letter `apiAsTable`'s lines give each: the query
 * (`q` with its default `{}`, `Q` without), the body (`b`), the bytes it sends (`d` of the type its
 * line names, `D` of their own type or else that one), and the preconditions (`h` If-Match, `H`
 * with If-None-Match too); `-` for none. The options are always last, and have no letter. */
const ROLES: ReadonlyArray<readonly [string, RegExp, RegExp]> = [
  ['q', /^query: \w+ = \{\}$/, /^query,$/],
  ['Q', /^query: \w+$/, /^query,$/],
  ['b', /^body: [\w<>[\]]+$/, /^body,$/],
  ['d', /^data: Blob$/, /^data: \{ body: data, type: "([^"|]+)" \},$/],
  ['D', /^data: Blob$/, /^data: \{ body: data, type: data\.type \|\| "([^"|]+)" \},$/],
  ['h', /^headers: \{ readonly ifMatch\?: string \} = \{\}$/, /^headers: \{ "If-Match": headers\.ifMatch \},$/],
  ['H', /^headers: \{ readonly ifMatch\?: string; readonly ifNoneMatch\?: "\*" \} = \{\}$/, /^headers: \{ "If-Match": headers\.ifMatch, "If-None-Match": headers\.ifNoneMatch \},$/],
];

const METHOD = /\n {2}(?:\/\*\*[^\n]*\*\/\n {2})?(\w+)\(((?:[^()]|\([^()]*\))*)\): Promise<[^\n]*> \{\n {4}return this\.#transport\.call\(\{\n((?: {6}[^\n]*\n)+) {4}\}\) as Promise<[^\n]*>;\n {2}\}\n/y;

/** The parameters of a method's signature, each as written (`name: Type = default`). */
function paramsOf(list: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let current = '';
  for (const c of list) {
    if ('{<(['.includes(c)) depth++;
    if ('}>)]'.includes(c)) depth--;
    if (c === ',' && depth === 0) {
      out.push(current.trim());
      current = '';
    } else current += c;
  }
  if (current.trim() !== '') out.push(current.trim());
  return out;
}

/** One method as a line of `apiAsTable`'s: `NAME METHOD PATH ROLES [TYPE]`, its path's parameters
 * each `{}`. Throws on what the line can't say. */
function lineOf(name: string, params: string[], body: string): string {
  const fail = (why: string): never => {
    throw new Error(`@salsa/api's ${name}: ${why}, which the app's build can't write as a line of its table (web/scripts/api-methods.ts)`);
  };
  const fields = body.trimEnd().split('\n').map((l) => l.trim());
  const take = (re: RegExp): RegExpExecArray | null => {
    const m = re.exec(fields[0] ?? '');
    if (m !== null) fields.shift();
    return m;
  };
  const method = take(/^method: "([A-Z]+)",$/)?.[1] ?? fail('no method');
  const pathField = take(/^path: (?:"([^"`$]*)"|`((?:[^`$]|\$\{encodeURIComponent\(\w+\)\})*)`),$/) ?? fail('a path of another form');
  const pathText = pathField[1] ?? pathField[2]!;
  const pathNames = [...pathText.matchAll(/\$\{encodeURIComponent\((\w+)\)\}/g)].map((m) => m[1]!);
  const path = pathText.replace(/\$\{encodeURIComponent\(\w+\)\}/g, '{}');
  if (/[\s|]/.test(path) || path.replace(/\{\}/g, '').includes('{')) fail(`a path ${JSON.stringify(path)}`);
  if (params.pop() !== 'options?: CallOptions') fail('options that are not its last parameter');
  params.slice(0, pathNames.length).forEach((p, i) => {
    if (p !== `${pathNames[i]}: string`) fail(`a parameter ${JSON.stringify(p)} where the path's ${pathNames[i]} goes`);
  });
  let roles = '';
  let type = '';
  for (const param of params.slice(pathNames.length)) {
    const role = ROLES.find(([, signature, field]) => signature.test(param) && field.test(fields[0] ?? '')) ?? fail(`a parameter ${JSON.stringify(param)}`);
    const m = take(role[2])!;
    if (m[1] !== undefined) type = m[1];
    roles += role[0];
  }
  const raw = take(/^raw: "([^"|]+)",$/);
  if (raw !== null) {
    if (type !== '') fail('both bytes to send and a raw answer');
    type = raw[1]!;
  }
  take(/^signal: options\?\.signal,$/) ?? fail('no signal');
  if (/[dD]/.test(roles)) take(/^progress: options\?\.progress,$/) ?? fail('bytes to send and no progress');
  if (fields.length > 0) fail(`a field ${JSON.stringify(fields[0])}`);
  return [name, method, path, roles === '' ? '-' : roles, ...(type === '' ? [] : [type])].join(' ');
}

/** What makes each method from its line, in the class's place: the same request to the transport,
 * key for key, as the generated method's (api-methods.test.ts calls each of both). */
const MAKE = `
  static {
    for (const line of METHODS.split('|')) {
      const [name, method, path, roles, ...rest] = line.split(' ');
      const type = rest.join(' ');
      (Api.prototype as any)[name] = function (this: Api, ...args: any[]) {
        let at = 0;
        const request: any = { method, path: path.replace(/\\{\\}/g, () => encodeURIComponent(args[at++])) };
        for (const role of roles) {
          if (role === '-') continue;
          const arg = args[at++];
          if (role === 'q') request.query = arg === undefined ? {} : arg;
          else if (role === 'Q') request.query = arg;
          else if (role === 'b') request.body = arg;
          else if (role === 'd' || role === 'D') request.data = { body: arg, type: (role === 'D' && arg.type) || type };
          else {
            const headers = arg === undefined ? {} : arg;
            request.headers = role === 'h' ? { 'If-Match': headers.ifMatch } : { 'If-Match': headers.ifMatch, 'If-None-Match': headers.ifNoneMatch };
          }
        }
        if (type !== '' && request.data === undefined) request.raw = type;
        request.signal = args[at]?.signal;
        if (request.data !== undefined) request.progress = args[at]?.progress;
        return this.#transport.call(request);
      };
    }
  }
`;

const CLASS_HEAD = 'export class Api {\n  readonly #transport: Transport;\n\n  constructor(transport: Transport) {\n    this.#transport = transport;\n  }\n';

/**
 * api.ts with its `Api` class's methods (once without their operations' ids) as one string, a line
 * for each, which the class makes its methods from as it loads (`MAKE`): each method's name and
 * signature and the `call(…)` that ends it were most of what was left of the class, gzipped. Throws
 * on a member it can't write as a line: a generator that writes them differently must be looked at.
 * A method of `short` is named by its short name there.
 */
export function apiAsTable(code: string, short: ReadonlyMap<string, string> = new Map()): string {
  const start = code.indexOf(CLASS_HEAD);
  if (start === -1 || !code.endsWith('}\n')) throw new Error("@salsa/api's api.ts doesn't end with its Api class as the app's build reads it (web/scripts/api-methods.ts)");
  const lines: string[] = [];
  let at = start + CLASS_HEAD.length;
  for (;;) {
    METHOD.lastIndex = at;
    const m = METHOD.exec(code);
    if (m === null) break;
    const line = lineOf(m[1]!, paramsOf(m[2]!), m[3]!);
    lines.push(short.has(m[1]!) ? short.get(m[1]!)! + line.slice(m[1]!.length) : line);
    at = METHOD.lastIndex;
  }
  if (code.slice(at) !== '}\n') throw new Error(`@salsa/api's Api has a member the app's build can't read: ${JSON.stringify(code.slice(at, at + 80))} (web/scripts/api-methods.ts)`);
  return `${code.slice(0, start)}const METHODS = ${JSON.stringify(lines.join('|'))};\n\n${CLASS_HEAD}${MAKE}}\n`;
}

/** The names of the methods of api.ts's `Api`, in its order. */
export function apiMethodNames(code: string): string[] {
  const start = code.indexOf(CLASS_HEAD);
  if (start === -1) throw new Error("@salsa/api's api.ts has no Api class as the app's build reads it (web/scripts/api-methods.ts)");
  return [...code.slice(start + CLASS_HEAD.length).matchAll(/\n {2}(?:\/\*\*[^\n]*\*\/\n {2})?(\w+)\(/g)].map((m) => m[1]!);
}

interface Node {
  readonly type: string;
  readonly start: number;
  readonly end: number;
  readonly [key: string]: unknown;
}

const isNode = (v: unknown): v is Node => typeof v === 'object' && v !== null && typeof (v as { type?: unknown }).type === 'string';

/**
 * Where the module `code` (TypeScript or TSX, `file`) says one of `names`: `calls`, each
 * property read `x.NAME` (the name's place in the code), and `other`, the names it says any
 * other way: an identifier of any kind (a variable, a key, a member of a class, a parameter, a
 * name in a type), or a word of a string, a template or a regular expression.
 */
export function nameUses(file: string, code: string, names: ReadonlySet<string>): { calls: Array<{ name: string; start: number; end: number }>; other: Set<string> } {
  const parsed = parseSync(file, code);
  if (parsed.errors.length > 0) throw new Error(`${file}: ${parsed.errors[0]!.message} (web/scripts/api-methods.ts)`);
  const calls: Array<{ name: string; start: number; end: number }> = [];
  const other = new Set<string>();
  const words = (text: string) => {
    for (const m of text.matchAll(/[A-Za-z_$][\w$]*/g)) if (names.has(m[0])) other.add(m[0]);
  };
  const visit = (node: Node) => {
    const property = node['property'];
    if (node.type === 'MemberExpression' && node['computed'] !== true && isNode(property) && property.type === 'Identifier' && names.has(property['name'] as string)) {
      calls.push({ name: property['name'] as string, start: property.start, end: property.end });
      if (isNode(node['object'])) visit(node['object']);
      return;
    }
    if (typeof node['name'] === 'string') words(node['name']);
    if (node.type === 'Literal') words(code.slice(node.start, node.end));
    if (node.type === 'TemplateElement') words(code.slice(node.start, node.end));
    for (const value of Object.values(node)) {
      if (Array.isArray(value)) for (const v of value) isNode(v) && visit(v);
      else if (isNode(value)) visit(value);
    }
  };
  visit(parsed.program as unknown as Node);
  return { calls, other };
}

const LETTERS = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ';

/**
 * The short name of each of `names` (the methods, in the class's order) that the build may name
 * short: one that `calls` counts a call of, `other` doesn't hold and `named` doesn't keep. The
 * most called get a letter, the rest two; none is a name of `names` itself.
 */
export function shortNames(names: readonly string[], calls: ReadonlyMap<string, number>, other: ReadonlySet<string>, named: (name: string) => boolean): Map<string, string> {
  const short = names.filter((n) => (calls.get(n) ?? 0) > 0 && !other.has(n) && !named(n));
  const taken = new Set(names);
  const free = [...LETTERS, ...[...LETTERS].flatMap((a) => [...LETTERS].map((b) => a + b))].filter((n) => !taken.has(n));
  const byCalls = short.map((n, at) => ({ n, at })).sort((a, b) => calls.get(b.n)! - calls.get(a.n)! || a.at - b.at);
  if (byCalls.length > free.length) throw new Error("@salsa/api's Api has more methods than the app's build has short names (web/scripts/api-methods.ts)");
  return new Map(byCalls.map(({ n }, i) => [n, free[i]!]));
}

/** `code` with each of `uses` (`nameUses`' calls) whose name `short` has named by its short name. */
export function withShortCalls(code: string, uses: ReadonlyArray<{ name: string; start: number; end: number }>, short: ReadonlyMap<string, string>): string {
  let out = code;
  for (const { name, start, end } of [...uses].sort((a, b) => b.start - a.start)) {
    const to = short.get(name);
    if (to !== undefined) out = out.slice(0, start) + to + out.slice(end);
  }
  return out;
}

function sources(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir).sort()) {
    const file = path.join(dir, name);
    if (statSync(file).isDirectory()) sources(file, out);
    else if (/\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) && !name.endsWith('.d.ts')) out.push(file);
  }
  return out;
}

/** What the build names short: the directories of Salsa's own sources that it bundles (every
 * module of theirs is read, and a bundled module of any other directory mustn't say a short
 * method's name), and the methods that keep their names whatever says them. */
export interface ShortOptions {
  readonly sources: readonly string[];
  readonly named: (name: string) => boolean;
}

/** Whether the module `code` (@salsa/api's index.ts, its transport) reads a call's operation: the
 * word in its code, comments aside. */
export function readsOperation(code: string): boolean {
  return /\boperation\b/.test(code.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, ''));
}

/** The Vite plugin: applies `apiWithoutMethods`, `apiWithoutOperationIds` and `apiAsTable` to @salsa/api's
 * generated module. A build that never loaded that module fails, as the schemas' plugin does
 * (schema-descriptions.ts), and so does one whose transport (index.ts) reads the operation.
 * With `short`, the methods are named short where they may be (`shortNames`), in the table and at
 * each call in the sources' modules; a chunk that still says a short method's own name fails the
 * build. */
export function apiMethodsLeftOut(names: readonly string[], short?: ShortOptions): Plugin {
  let applied = false;
  let renamed = new Map<string, string>();
  const dir = `${path.sep}packages${path.sep}api${path.sep}src${path.sep}`;
  const generated = (file: string) => file.endsWith(`${dir}api.ts`);
  return {
    name: 'salsa-api-methods-left-out',
    enforce: 'pre',
    buildStart() {
      applied = false;
      renamed = new Map();
      if (short === undefined) return;
      const files = short.sources.flatMap((d) => sources(d));
      const api = files.find(generated);
      if (api === undefined) this.error("the sources the build names the API's methods short in hold no packages/api/src/api.ts (web/scripts/api-methods.ts)");
      const methods = apiMethodNames(apiWithoutMethods(readFileSync(api, 'utf8'), names));
      const all = new Set(methods);
      const calls = new Map<string, number>();
      const other = new Set<string>();
      for (const file of files) {
        if (generated(file)) continue;
        const uses = nameUses(file, readFileSync(file, 'utf8'), all);
        for (const { name } of uses.calls) calls.set(name, (calls.get(name) ?? 0) + 1);
        for (const name of uses.other) other.add(name);
      }
      renamed = shortNames(methods, calls, other, short.named);
    },
    transform(code, id) {
      const file = id.split('?')[0]!;
      if (file.endsWith(`${dir}index.ts`) && readsOperation(code)) {
        this.error("@salsa/api's transport (index.ts) reads a call's operation, which the app's build leaves out (web/scripts/api-methods.ts)");
      }
      if (generated(file)) {
        applied = true;
        return { code: apiAsTable(apiWithoutOperationIds(apiWithoutMethods(code, names)), renamed), map: null };
      }
      if (renamed.size === 0 || short === undefined || !/\.tsx?$/.test(file) || !short.sources.some((d) => file.startsWith(d + path.sep))) return null;
      const all = new Set(renamed.keys());
      // Not a module that says none of them (most): it isn't parsed.
      if (![...all].some((name) => code.includes(name))) return null;
      const uses = nameUses(file, code, all);
      if (uses.other.size > 0) this.error(`${file} says ${[...uses.other].join(', ')}, which the build names short, and not as a call: it changed during the build (web/scripts/api-methods.ts)`);
      return uses.calls.length === 0 ? null : { code: withShortCalls(code, uses.calls, renamed), map: null };
    },
    generateBundle(_options, bundle) {
      if (!applied) this.error("the build loaded no packages/api/src/api.ts: where is @salsa/api's Api now? (web/scripts/api-methods.ts)");
      for (const chunk of Object.values(bundle ?? {})) {
        if (chunk.type !== 'chunk') continue;
        const said = [...renamed.keys()].filter((name) => new RegExp(`(?<![\\w$])${name}(?![\\w$])`).test(chunk.code));
        if (said.length > 0) this.error(`${chunk.fileName} says ${said.join(', ')}: the build named the method short, and something it bundles says the name still (web/scripts/api-methods.ts)`);
      }
    },
  };
}
