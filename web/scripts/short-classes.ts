// The app's class names, written short in its build: a class that the style sheet has a rule for
// and the sources name only as a word of a literal `class="…"` is `_a`, `_b`… in the built CSS and
// in each such attribute, the most written first. The rules and the elements they match are the
// same, so the page looks the same: only the names differ. A class name was about 11 letters, in
// the sheet's selectors and again in the views' chunks: 0.9 kB of app_css_kb, gzipped, which nothing
// else in the sheet gives (gzip already packs a repeated declaration, so merging rules saves next
// to nothing; the names are what is left).
//
// A class keeps its name wherever a short one could miss a place that names it:
// - a string or a template of the sources names it anywhere else (`classList`, `closest('.x')`, a
//   prop that becomes a class, a `class={…}` that chooses between two): that place would still
//   say the long name;
// - it could be built from parts: it begins with what a template or a `+` that becomes a class has
//   before a value (`run-${state}`), or ends with what one has after it (`classParts`). What
//   becomes a class is the value of a `class` or a `className`, an argument of `classList`'s
//   methods, and whatever such a value reads: a variable of its module, a prop or a property of
//   that name anywhere in its package. A template's piece is a whole word, not a part, when what
//   stands beside it can only be nothing or begin with a space (`ds-card${needs ? ' needs' : ''}`);
// - a browser test, a tool or a check names it (`named`): a test that finds `.run-row` finds it in
//   the built page. A test should find what it needs by test id or role, and one that names a
//   class keeps that class long from the next build on;
// - no literal `class="…"` names it: its elements come from elsewhere (a library's light DOM).
// What this can't see is a class built from parts that reach a `class` some other way (through a
// call's parameter, an array) and that a `class="…"` also writes whole: the app has none, and
// builds no class from parts at all.
//
// The short names begin with `_`, which no class of the app or of a library in its page does, and
// one that the sources or the sheet already name is skipped.

import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { parseSync, type Plugin } from 'vite';

interface Node {
  readonly type: string;
  readonly start: number;
  readonly end: number;
  readonly [key: string]: unknown;
}

const isNode = (v: unknown): v is Node => typeof v === 'object' && v !== null && typeof (v as { type?: unknown }).type === 'string';

const WORDS = /[\w-]+/g;
/** A literal `class="…"` this rewrites: its words and the spaces between them, nothing escaped. */
const PLAIN = /^(["'])[\w\s-]*\1$/;
/** How the sources name classes. */
export interface ClassUses {
  /** Each word of a literal `class="…"`, and how many times. */
  readonly literal: Map<string, number>;
  /** Each word of any other string or template. */
  readonly told: Set<string>;
  /** What a template or a `+` that may become a class has just before a value, and just after
   * one (`classParts` fills them). */
  readonly prefixes: Set<string>;
  readonly suffixes: Set<string>;
  /** What becomes a class for certain: the value of a `class` or a `className` (an attribute, a
   * property, what `.className` is set to), an argument of `classList`'s methods. */
  readonly sinks: Value[];
  /** By module and name (`local()`), the values a variable of that name is given there: what it
   * is declared or set to, its default, what a function of that name returns, its calls' arguments. */
  readonly given: Map<string, Value[]>;
  /** By package and name, the values an attribute or a property of that name is given, in any of
   * the package's modules. */
  readonly props: Map<string, Value[]>;
  /** By module and name, what a pattern binds that name from: the properties it takes it from
   * (`{ class: own }`) and the names it binds beside it (`[open, setOpen]`). */
  readonly bound: Map<string, { props: string[]; beside: string[] }>;
}

/** A value, the module it is in, and the package that module is of. */
interface Value {
  readonly file: string;
  readonly pack: string;
  readonly node: Node;
}

const local = (file: string, name: string): string => `${file}\n${name}`;

export const noUses = (): ClassUses => ({ literal: new Map(), told: new Set(), prefixes: new Set(), suffixes: new Set(), sinks: [], given: new Map(), props: new Map(), bound: new Map() });

function parse(file: string, code: string): Node {
  const parsed = parseSync(file, code);
  if (parsed.errors.length > 0) throw new Error(`${file} doesn't parse: ${parsed.errors[0]!.message} (web/scripts/short-classes.ts)`);
  return parsed.program as unknown as Node;
}

/** The literal `class="…"` attribute's value node, when `node` is one this rewrites. */
function classLiteral(node: Node): Node | null {
  if (node.type !== 'JSXAttribute') return null;
  const name = node['name'] as Node;
  const value = node['value'];
  if (name.type !== 'JSXIdentifier' || name['name'] !== 'class' || !isNode(value)) return null;
  return value.type === 'Literal' && typeof value['value'] === 'string' && PLAIN.test(String(value['raw'])) ? value : null;
}

/** The strings `node` can be, when it is a string, a template of text alone, or a choice between
 * such; else null. */
function stringsOf(node: Node): string[] | null {
  if (node.type === 'Literal') return typeof node['value'] === 'string' ? [node['value']] : null;
  if (node.type === 'ParenthesizedExpression') return stringsOf(node['expression'] as Node);
  if (node.type === 'TemplateLiteral') {
    const quasis = node['quasis'] as Node[];
    return quasis.length === 1 ? [String((quasis[0]!['value'] as { cooked: string }).cooked)] : null;
  }
  if (node.type === 'ConditionalExpression') {
    const [a, b] = [stringsOf(node['consequent'] as Node), stringsOf(node['alternate'] as Node)];
    return a === null || b === null ? null : [...a, ...b];
  }
  return null;
}

const children = (node: Node): Node[] => Object.values(node).flatMap((value) => (Array.isArray(value) ? value.filter(isNode) : isNode(value) ? [value] : []));

/** A name that isn't computed: an identifier's, a JSX one's, a string key's. */
function nameOf(node: unknown): string | null {
  if (!isNode(node)) return null;
  if (node.type === 'Identifier' || node.type === 'JSXIdentifier') return String(node['name']);
  return node.type === 'Literal' && typeof node['value'] === 'string' ? node['value'] : null;
}

/** Whether a call's arguments are classes: `….classList.add(…)` and its other methods, and
 * `setAttribute('class', …)`. */
function takesClasses(callee: Node, args: readonly Node[]): boolean {
  if (callee.type !== 'MemberExpression' || callee['computed'] === true) return false;
  const object = callee['object'] as Node;
  if (object.type === 'MemberExpression' && object['computed'] !== true && nameOf(object['property']) === 'classList') return true;
  return nameOf(callee['property']) === 'setAttribute' && args[0] !== undefined && nameOf(args[0]) === 'class';
}

/** Adds to `uses` how the module `file` (its text `code`), of the package `pack`, names classes. */
export function readClassUses(file: string, code: string, uses: ClassUses, pack = ''): void {
  const add = (map: Map<string, Value[]>, key: string | null, node: unknown): void => {
    if (key !== null && isNode(node)) map.set(key, [...(map.get(key) ?? []), { file, pack, node }]);
  };
  const give = (name: string | null, node: unknown): void => add(uses.given, name === null ? null : local(file, name), node);
  const prop = (name: string | null, node: unknown): void => add(uses.props, name === null ? null : local(pack, name), node);
  const sink = (node: unknown): void => {
    if (isNode(node)) uses.sinks.push({ file, pack, node });
  };
  const bind = (name: string | null, props: Array<string | null>, beside: Array<string | null>): void => {
    if (name === null) return;
    const at = uses.bound.get(local(file, name)) ?? { props: [], beside: [] };
    at.props.push(...props.filter((n) => n !== null));
    at.beside.push(...beside.filter((n) => n !== null));
    uses.bound.set(local(file, name), at);
  };
  /** What a function returns: its expression, or each `return`'s, its inner functions' aside. */
  const returns = (fn: Node): Node[] => {
    const body = fn['body'];
    if (!isNode(body)) return [];
    if (body.type !== 'BlockStatement') return [body];
    const found: Node[] = [];
    const walk = (node: Node): void => {
      if (node.type === 'ReturnStatement' && isNode(node['argument'])) found.push(node['argument']);
      for (const child of children(node)) if (!/Function/.test(child.type)) walk(child);
    };
    walk(body);
    return found;
  };
  const visit = (node: Node): void => {
    const literal = classLiteral(node);
    if (literal !== null) {
      for (const word of String(literal['value']).match(WORDS) ?? []) uses.literal.set(word, (uses.literal.get(word) ?? 0) + 1);
      return;
    }
    if (node.type === 'JSXText') return;
    if (node.type === 'Literal' && typeof node['value'] === 'string') for (const word of node['value'].match(WORDS) ?? []) uses.told.add(word);
    if (node.type === 'TemplateElement') {
      const value = node['value'] as { cooked: string | null; raw: string };
      for (const word of (value.cooked ?? value.raw).match(WORDS) ?? []) uses.told.add(word);
    }
    switch (node.type) {
      case 'JSXAttribute': {
        const name = nameOf(node['name']);
        const value = isNode(node['value']) && node['value'].type === 'JSXExpressionContainer' ? node['value']['expression'] : node['value'];
        if (name === 'class' || name === 'className') sink(value);
        prop(name, value);
        break;
      }
      case 'Property': {
        const name = node['computed'] === true ? null : nameOf(node['key']);
        const value = node['value'];
        // In a pattern (`{ class: own = '' }`), the name it binds takes the property's.
        if (isNode(value) && (value.type === 'Identifier' || value.type === 'AssignmentPattern')) bind(nameOf(value.type === 'AssignmentPattern' ? value['left'] : value), [name], []);
        if (name === 'class' || name === 'className') sink(value);
        prop(name, value);
        break;
      }
      case 'VariableDeclarator': {
        const id = node['id'] as Node;
        const init = node['init'];
        if (id.type === 'ArrayPattern') {
          const names = (id['elements'] as unknown[]).map((e) => nameOf(isNode(e) && e.type === 'AssignmentPattern' ? e['left'] : e));
          for (const name of names) {
            bind(name, [], names);
            give(name, init);
          }
        } else if (isNode(init) && /Function/.test(init.type)) for (const value of returns(init)) give(nameOf(id), value);
        else give(nameOf(id), init);
        break;
      }
      case 'FunctionDeclaration':
        for (const value of returns(node)) give(nameOf(node['id']), value);
        break;
      case 'AssignmentPattern':
        give(nameOf(node['left']), node['right']);
        break;
      case 'AssignmentExpression': {
        const left = node['left'] as Node;
        if (left.type === 'MemberExpression' && left['computed'] !== true) {
          if (nameOf(left['property']) === 'className') sink(node['right']);
          prop(nameOf(left['property']), node['right']);
        } else give(nameOf(left), node['right']);
        break;
      }
      case 'CallExpression': {
        const callee = node['callee'] as Node;
        const args = node['arguments'] as Node[];
        if (takesClasses(callee, args)) for (const arg of args) sink(arg);
        else if (callee.type === 'Identifier') for (const arg of args) give(nameOf(callee), arg);
        break;
      }
      default:
    }
    for (const child of children(node)) visit(child);
  };
  visit(parse(file, code));
}

/**
 * Fills `uses.prefixes` and `uses.suffixes`: the parts a class could be built from. Read from each
 * value that becomes a class (`sinks`), and from each value that such a value reads, and so on: a
 * variable's, in its module (what it is declared or set to, a function's returns and its calls'
 * arguments); a prop's or a property's, wherever an element or an object sets one of that name.
 * Names are followed, not scopes: two variables of one name in a module are one here, and two
 * props of one name anywhere, so more is read than is needed, never less.
 */
export function classParts(uses: ClassUses): void {
  const part = (text: string, before: boolean, after: boolean): void => {
    const [head, tail] = [/[\w-]+$/.exec(text)?.[0], /^[\w-]+/.exec(text)?.[0]];
    if (before && head !== undefined) uses.prefixes.add(head);
    if (after && tail !== undefined) uses.suffixes.add(tail);
  };
  const followed = new Set<string>();
  const todo: Array<() => void> = [];
  const seen = new Set<Node>();
  const followProp = (pack: string, name: string | null): void => {
    if (name === null || followed.has(`prop\n${local(pack, name)}`)) return;
    followed.add(`prop\n${local(pack, name)}`);
    todo.push(() => {
      for (const value of uses.props.get(local(pack, name)) ?? []) read(value, value.node, null);
    });
  };
  const follow = (at: Value, name: string | null): void => {
    if (name === null || followed.has(local(at.file, name))) return;
    followed.add(local(at.file, name));
    todo.push(() => {
      const bound = uses.bound.get(local(at.file, name));
      for (const prop of bound?.props ?? []) followProp(at.pack, prop);
      for (const beside of bound?.beside ?? []) follow(at, beside);
      for (const value of uses.given.get(local(at.file, name)) ?? []) read(value, value.node, null);
    });
  };
  const read = (at: Value, node: Node, parent: Node | null): void => {
    if (seen.has(node)) return;
    seen.add(node);
    if (node.type === 'Identifier' || node.type === 'JSXIdentifier') follow(at, String(node['name']));
    if (node.type === 'MemberExpression' && node['computed'] !== true) {
      // `props.tone`: the prop, not a variable of that name.
      followProp(at.pack, nameOf(node['property']));
      read(at, node['object'] as Node, node);
      return;
    }
    // An operand of `+`: what it joins is a part on either side.
    if (node.type === 'Literal' && typeof node['value'] === 'string' && parent?.type === 'BinaryExpression' && parent['operator'] === '+') part(node['value'], true, true);
    if (node.type === 'TemplateLiteral') {
      const quasis = node['quasis'] as Node[];
      const expressions = node['expressions'] as Node[];
      quasis.forEach((quasi, i) => {
        const value = quasi['value'] as { cooked: string | null; raw: string };
        const next = i < expressions.length ? stringsOf(expressions[i]!) : [''];
        const last = i > 0 ? stringsOf(expressions[i - 1]!) : [''];
        part(value.cooked ?? value.raw, next === null || next.some((v) => v !== '' && !/^\s/.test(v)), last === null || last.some((v) => v !== '' && !/\s$/.test(v)));
      });
    }
    for (const [key, value] of Object.entries(node)) {
      // What only chooses the value isn't the value: a condition, the left of `&&`.
      if ((node.type === 'ConditionalExpression' && key === 'test') || (node.type === 'LogicalExpression' && node['operator'] === '&&' && key === 'left')) continue;
      if (Array.isArray(value)) for (const v of value) isNode(v) && read(at, v, node);
      else if (isNode(value)) read(at, value, node);
    }
  };
  for (const sink of uses.sinks) read(sink, sink.node, null);
  for (let next = todo.pop(); next !== undefined; next = todo.pop()) next();
}

/** `css` with each class name of a selector written as `rename` gives it (null leaves it). The
 * comments, the strings and the at-rules' own words are left as they are. */
export function withClassesRenamed(css: string, rename: (name: string) => string | null): string {
  // The same text with its comments and strings blanked, so that a brace or a dot in one is none.
  const bare = css.replace(/\/\*[\s\S]*?\*\/|"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'/g, (text) => ' '.repeat(text.length));
  const cuts: Array<{ start: number; end: number; text: string }> = [];
  for (const prelude of bare.matchAll(/[^{};]*\{/g)) {
    if (prelude[0].trimStart().startsWith('@')) continue;
    for (const name of prelude[0].matchAll(/\.(-?[_a-zA-Z][\w-]*)/g)) {
      const to = rename(name[1]!);
      const start = prelude.index + name.index + 1;
      if (to !== null) cuts.push({ start, end: start + name[1]!.length, text: to });
    }
  }
  let out = css;
  for (const { start, end, text } of cuts.sort((a, b) => b.start - a.start)) out = out.slice(0, start) + text + out.slice(end);
  return out;
}

/** The class names `css`'s selectors have, and how many times each. */
export function classesOf(css: string): Map<string, number> {
  const found = new Map<string, number>();
  withClassesRenamed(css, (name) => {
    found.set(name, (found.get(name) ?? 0) + 1);
    return null;
  });
  return found;
}

/** The `n`th short name: `_a` … `_z`, `_aa` … */
function shortName(n: number): string {
  let name = '';
  for (let k = n; ; k = Math.floor(k / 26) - 1) {
    name = String.fromCharCode(97 + (k % 26)) + name;
    if (k < 26) return `_${name}`;
  }
}

/**
 * The short name of each class that gets one: a class of `classes` (the sheet's, `classesOf`) that
 * a literal `class="…"` names, that `uses` tells nowhere else and no part could build, and that no
 * word of `named` is. The most written (in the sheet and the attributes, by the letters it saves)
 * take the shortest names.
 */
export function shortClasses(classes: ReadonlyMap<string, number>, uses: ClassUses, named: ReadonlySet<string>): Map<string, string> {
  const built = (name: string): boolean => [...uses.prefixes].some((p) => name.startsWith(p)) || [...uses.suffixes].some((s) => name.endsWith(s));
  const weight = (name: string): number => ((classes.get(name) ?? 0) + (uses.literal.get(name) ?? 0)) * name.length;
  const short = [...classes.keys()]
    .filter((name) => uses.literal.has(name) && !uses.told.has(name) && !named.has(name) && !built(name) && name.length > 3)
    .sort((a, b) => weight(b) - weight(a) || (a < b ? -1 : 1));
  const map = new Map<string, string>();
  let n = 0;
  for (const name of short) {
    let to = shortName(n++);
    while (classes.has(to) || uses.literal.has(to) || uses.told.has(to) || named.has(to)) to = shortName(n++);
    map.set(name, to);
  }
  return map;
}

/** `code` (the JSX module `file`) with each word of a literal `class="…"` that `map` has written
 * short; null when it has none. */
export function withShortClasses(file: string, code: string, map: ReadonlyMap<string, string>): string | null {
  const cuts: Array<{ start: number; end: number; text: string }> = [];
  const visit = (node: Node): void => {
    const literal = classLiteral(node);
    if (literal !== null) {
      const raw = String(literal['raw']);
      const text = raw.replace(WORDS, (word) => map.get(word) ?? word);
      if (text !== raw) cuts.push({ start: literal.start, end: literal.end, text });
      return;
    }
    for (const value of Object.values(node)) {
      if (Array.isArray(value)) for (const v of value) isNode(v) && visit(v);
      else if (isNode(value)) visit(value);
    }
  };
  visit(parse(file, code));
  if (cuts.length === 0) return null;
  let out = code;
  for (const { start, end, text } of cuts.sort((a, b) => b.start - a.start)) out = out.slice(0, start) + text + out.slice(end);
  return out;
}

/** The files under `dir` (none when it isn't there) whose names `wanted` takes, but for
 * node_modules, a build's output and the browser tests' pictures. */
function files(dir: string, wanted: (name: string) => boolean): string[] {
  if (!existsSync(dir)) return [];
  if (statSync(dir).isFile()) return wanted(path.basename(dir)) ? [dir] : [];
  return readdirSync(dir, { withFileTypes: true })
    .filter((e) => !['node_modules', 'dist', 'target'].includes(e.name) && !e.name.endsWith('-snapshots') && !e.name.startsWith('.'))
    .flatMap((e) => (e.isDirectory() ? files(path.join(dir, e.name), wanted) : wanted(e.name) ? [path.join(dir, e.name)] : []))
    .sort();
}

/** The text files under `dir`, one of the trees whose words keep a class's name long. In a
 * checkout they are the ones git has or would take (`git ls-files -co --exclude-standard`), so
 * that a file git ignores (a tool of one's own, a run's output) changes no build: a checkout's
 * build is a clean copy's. Elsewhere (a copy with no repository of its own, a test's directory),
 * every one that is there. */
function namedFiles(dir: string): string[] {
  const all = files(dir, (name) => TEXT.test(name));
  if (!existsSync(dir)) return all;
  try {
    const git = (...args: string[]) => execFileSync('git', args, { cwd: dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], maxBuffer: 1 << 26 });
    const top = git('rev-parse', '--show-toplevel').trim();
    // The repository this build's web/ is in, and no other's (a copy made inside a checkout).
    if (path.resolve(top) !== path.resolve(import.meta.dirname, '..', '..')) return all;
    const known = new Set(git('ls-files', '-co', '--exclude-standard', '-z', '--', '.').split('\0').map((f) => path.resolve(dir, f)));
    return all.filter((file) => known.has(path.resolve(file)));
  } catch {
    return all;
  }
}

const TEXT = /\.(?:ts|tsx|mts|js|mjs|cjs|py|sh|md|json|html|css|toml|ya?ml|txt)$|^[^.]+$/;

/** How the modules under each of `packages` name classes (their tests aside; each directory is a
 * package), the classes of the style sheets under them, and the words of every text file under
 * `named`. */
export function readSources(packages: readonly string[], named: readonly string[]): { classes: Map<string, number>; uses: ClassUses; named: Set<string> } {
  const uses = noUses();
  const classes = new Map<string, number>();
  for (const dir of packages) {
    for (const file of files(dir, (name) => /\.tsx?$/.test(name) && !/\.(?:test|d)\.tsx?$/.test(name))) {
      if (file.includes(`${path.sep}codecs${path.sep}`)) continue;
      readClassUses(file, readFileSync(file, 'utf8'), uses, dir);
    }
    for (const file of files(dir, (name) => name.endsWith('.css'))) {
      for (const [name, n] of classesOf(readFileSync(file, 'utf8'))) classes.set(name, (classes.get(name) ?? 0) + n);
    }
  }
  classParts(uses);
  const words = new Set<string>();
  for (const dir of named) {
    for (const file of namedFiles(dir)) {
      for (const word of readFileSync(file, 'utf8').match(WORDS) ?? []) words.add(word);
    }
  }
  return { classes, uses, named: words };
}

/**
 * The Vite plugin, in a build only: the short names from `app` (the app's sources, whose style
 * sheets' classes and `class="…"` are written short), `libraries` (their sources, which only tell
 * names) and `named` (the trees whose every word keeps a class long: the browser tests, the tools,
 * the checks; one that isn't there is skipped). It goes before the step that writes `class` itself
 * short (short-props.ts).
 */
export function shortClassNames({ app, libraries, named }: { readonly app: string; readonly libraries: readonly string[]; readonly named: readonly string[] }): Plugin {
  let map = new Map<string, string>();
  const inApp = (file: string): boolean => file.startsWith(app + path.sep);
  return {
    name: 'salsa-app-short-classes',
    apply: 'build',
    enforce: 'pre',
    buildStart() {
      const read = readSources([app, ...libraries], named);
      map = shortClasses(read.classes, read.uses, read.named);
      if (map.size === 0) this.error("the build wrote no class short: how do the app's views name their classes now? (web/scripts/short-classes.ts)");
    },
    transform(code, id) {
      const file = id.split('?')[0]!;
      if (!inApp(file)) return null;
      try {
        if (file.endsWith('.css')) return { code: withClassesRenamed(code, (name) => map.get(name) ?? null), map: null };
        if (!file.endsWith('.tsx')) return null;
        const out = withShortClasses(file, code, map);
        return out === null ? null : { code: out, map: null };
      } catch (e) {
        this.error((e as Error).message);
      }
    },
  };
}
