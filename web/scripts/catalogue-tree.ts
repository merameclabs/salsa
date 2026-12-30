// The app's English catalogue (app/src/messages/en.ts) is one object of about 1,400 dotted keys,
// and the keys were a third of it gzipped (6 kB of its 18):
// each one spelled out whole (`target.field.login.auth.kdc.help`), its prefix again and again.
// So the app's build writes the module as a tree of the keys' parts, which the module flattens
// back into the same object when it loads: `en` is the source's, key for key and value for value,
// so `t()`, `has()` and every caller are unchanged. Its order isn't kept (a key's siblings are
// gathered under their parent), and nothing reads the catalogue in order.
//
// In the tree, a key's part names its child; a string is a message, a pair `[one, other]` a
// plural (`{one, other}` in the source), and an object the keys under that part. A key that is
// also the prefix of others (`app.title`, `app.title.waiting`) keeps its message under `''`.
// The tests and `vite dev` read the source as it is: this is the app's built bundle only.
//
// With `split` (the app's build), the module keeps only the keys the entry needs, and the rest
// load with the lazily loaded views that use them: each group's words are a module of their own,
// which adds them to `en` with the same `flat` (catalogue-split.ts says how the keys are split).

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { type Plugin, transformWithOxc } from 'vite';

import { numberedKeys, positionalParams, type Split, splitApp } from './catalogue-split.ts';

type Message = string | { readonly one: string; readonly other: string };
type Tree = { [part: string]: string | readonly [string, string] | Tree };

/** What the built module runs to make the catalogue again: `flat(tree)`. Kept as source, so
 * the module carries it, and tested by running the module (catalogue-tree.test.ts). */
const FLAT = `function flat(tree, prefix = '', out = {}) {
  for (const part in tree) {
    const value = tree[part];
    const key = part === '' ? prefix : prefix === '' ? part : prefix + '.' + part;
    if (typeof value === 'string') out[key] = value;
    else if (Array.isArray(value)) out[key] = { one: value[0], other: value[1] };
    else flat(value, key, out);
  }
  return out;
}`;

function isPlural(value: unknown): value is { one: string; other: string } {
  if (typeof value !== 'object' || value === null) return false;
  const keys = Object.keys(value).sort();
  const v = value as Record<string, unknown>;
  return keys.length === 2 && keys[0] === 'one' && keys[1] === 'other' && typeof v['one'] === 'string' && typeof v['other'] === 'string';
}

/** The catalogue `en` as a tree of its keys' parts. Throws on a key with an empty part and on a
 * value that is neither a string nor `{one, other}` of strings: the tree has no way to say it. */
export function catalogueTree(en: Readonly<Record<string, Message>>): Tree {
  const root: Tree = {};
  for (const [key, message] of Object.entries(en)) {
    const parts = key.split('.');
    if (parts.some((p) => p === '')) throw new Error(`the catalogue's key ${JSON.stringify(key)} has an empty part (web/scripts/catalogue-tree.ts)`);
    let value: string | readonly [string, string];
    if (typeof message === 'string') value = message;
    else if (isPlural(message)) value = [message.one, message.other];
    else throw new Error(`the catalogue's ${key} is neither a string nor {one, other} (web/scripts/catalogue-tree.ts)`);
    let node = root;
    for (const part of parts.slice(0, -1)) {
      const child = node[part];
      if (child === undefined) node = node[part] = {};
      else if (typeof child === 'string' || Array.isArray(child)) node = node[part] = { '': child as string | readonly [string, string] };
      else node = child as Tree;
    }
    const last = parts.at(-1)!;
    const there = node[last];
    if (there !== undefined && typeof there === 'object' && !Array.isArray(there)) (there as Tree)[''] = value;
    else node[last] = value;
  }
  return root;
}

/** What adds the numbered keys' messages to the catalogue: `fill(out, first, list)`, the message
 * of number `first + i` from the `i`th part of `list` between `|`s (a plural its `one` and its
 * `other` on two lines). One string rather than a list of them: a `|` between two messages is one
 * character, where a list's `","` was three (0.37 kB of app_js_kb, gzipped).
 * No message holds a `|` or a line break (`lines`). */
const FILL = `function fill(out, at, list) {
  if (list !== '') {
    for (const line of list.split('|')) {
      const [one, other] = line.split('\\n');
      out[at++] = other === undefined ? one : { one, other };
    }
  }
  return out;
}`;

/** `messages` as `fill`'s list. Throws on a message that is empty, or holds a `|` or a line break:
 * the list would read it as two messages, or as a plural. */
function lines(messages: readonly Message[]): string {
  return messages
    .map((m) => {
      for (const text of typeof m === 'string' ? [m] : [m.one, m.other]) {
        if (text === '' || /[\n|]/.test(text)) throw new Error(`the catalogue's message ${JSON.stringify(text)} is empty, or holds a | or a line break, which its numbered list can't say (web/scripts/catalogue-tree.ts)`);
      }
      return typeof m === 'string' ? m : `${m.one}\n${m.other}`;
    })
    .join('|');
}

/** The numbered keys (catalogue-split.ts): each one's number, and the range of numbers this
 * module adds as a list; `positional`, the numbers whose messages take their params by position,
 * each with its placeholders in that order (none when left out). */
export interface Numbers {
  readonly ids: ReadonlyMap<string, number>;
  readonly range: readonly [number, number];
  readonly positional?: ReadonlyMap<number, readonly string[]>;
}

const NONE: Numbers = { ids: new Map(), range: [0, 0] };

/** The numbers of the split's module `range` (`''` en.ts, else a group's id). */
function numbersOf(split: Split, range: string, positional: ReadonlyMap<number, readonly string[]>): Numbers {
  return { ids: split.ids, range: split.ranges.get(range) ?? [0, 0], positional };
}

const PLACEHOLDER = /\{([a-z][a-z0-9_]*)\}/g;

/** `text` with each placeholder named by its place in `order` (`{name}` is `{0}`). Throws on one
 * `order` hasn't, and on a text that says `{0}` itself: `t()` would fill it. */
function byPosition(text: string, order: readonly string[] | undefined): string {
  if (/\{\d+\}/.test(text)) throw new Error(`the catalogue's message ${JSON.stringify(text)} holds a number in braces, which the build's messages name a param by (web/scripts/catalogue-tree.ts)`);
  if (order === undefined) return text;
  return text.replace(PLACEHOLDER, (_, name: string) => {
    const at = order.indexOf(name);
    if (at === -1) throw new Error(`the catalogue's message ${JSON.stringify(text)} has a placeholder {${name}} that its calls' params don't (web/scripts/catalogue-tree.ts)`);
    return `{${at}}`;
  });
}

/** `en` as the arguments of `fill(TREE_MADE, FIRST, LIST)`: the keys of the range as a list of
 * their messages, and the rest as a tree (`tree` is what makes it). A key numbered outside the
 * range has the message of a number of en.ts's (catalogue-split.ts), which carries it: it isn't
 * carried again. A message of `numbers.positional` names its placeholders by their places.
 * Throws when `en` lacks a key of the range: the list would put the next message at its number. */
function parts(en: Readonly<Record<string, Message>>, numbers: Numbers, tree: (json: string) => string): string {
  const [first, after] = numbers.range;
  const list: Array<Message | undefined> = new Array<Message | undefined>(after - first).fill(undefined);
  const rest: Record<string, Message> = {};
  for (const [key, message] of Object.entries(en)) {
    const id = numbers.ids.get(key);
    if (id === undefined) rest[key] = message;
    else if (id >= first && id < after) {
      const order = numbers.positional?.get(id);
      list[id - first] = typeof message === 'string' ? byPosition(message, order) : { one: byPosition(message.one, order), other: byPosition(message.other, order) };
    }
  }
  const missing = list.indexOf(undefined);
  if (missing !== -1) throw new Error(`the catalogue's words have no message numbered ${first + missing} (web/scripts/catalogue-tree.ts)`);
  return `fill(${tree(JSON.stringify(catalogueTree(rest)))}, ${first}, ${JSON.stringify(lines(list as Message[]))})`;
}

/** The module that makes `en` from its tree: what the build bundles in place of en.ts. It exports
 * `flat` and `fill` too, for the words that load later. */
export function catalogueModule(en: Readonly<Record<string, Message>>, numbers: Numbers = NONE): string {
  return `${FLAT}\n${FILL}\nexport const en = ${parts(en, numbers, (t) => `flat(${t})`)};\nexport { flat, fill };\n`;
}

/** A group's words: the module that adds them to `en` (catalogueModule's, from `enId`). */
export function wordsModule(en: Readonly<Record<string, Message>>, enId: string, numbers: Numbers = NONE): string {
  return `import { en, flat, fill } from ${JSON.stringify(enId)};\n${parts(en, numbers, (t) => `flat(${t}, '', en)`)};\n`;
}

/** `en` with only `keys`. */
function only(en: Readonly<Record<string, Message>>, keys: ReadonlySet<string>): Record<string, Message> {
  return Object.fromEntries(Object.entries(en).filter(([k]) => keys.has(k)));
}

const EN = `${path.sep}app${path.sep}src${path.sep}messages${path.sep}en.ts`;

/** en.ts's `en`, from its code once the build has stripped its types (an object of literals, no
 * import), run as a module of its own. */
async function enOf(code: string): Promise<Readonly<Record<string, Message>>> {
  const module = (await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`)) as { en?: unknown };
  if (typeof module.en !== 'object' || module.en === null) throw new Error('app/src/messages/en.ts exports no `en` (web/scripts/catalogue-tree.ts)');
  return module.en as Readonly<Record<string, Message>>;
}

/** How the app's build splits the catalogue (catalogue-split.ts): its source directory (app/src),
 * the modules its pages load (main.tsx, frame/main.ts), and the other modules the bundler puts in
 * a chunk the entry loads (the design system's group). */
export interface SplitOptions {
  readonly srcDir: string;
  readonly entries: readonly string[];
  readonly entryAlso: { test(file: string): boolean };
}

const WORDS = 'salsa-words:';

/** The Vite plugin: writes en.ts as `catalogueModule` in the app's build. A build that never
 * loaded en.ts fails: the catalogue has moved, and would be bundled whole again with nothing
 * said. With `split`, en.ts keeps the entry's keys, and each module of a lazily loaded group
 * imports its group's words first; a build that loads a module of the app the split didn't read
 * fails, as its keys would be missed. */
export function catalogueAsTree(split?: SplitOptions): Plugin {
  let applied = false;
  let plan: { split: Split; en: Readonly<Record<string, Message>>; names: Map<string, string>; positional: Map<number, readonly string[]> } | null = null;
  const messages = split === undefined ? '' : path.join(split.srcDir, 'messages') + path.sep;
  return {
    name: 'salsa-app-catalogue-as-tree',
    apply: 'build',
    // After the TypeScript transform: the code is JavaScript.
    enforce: 'post',
    async buildStart() {
      applied = false;
      plan = null;
      if (split === undefined) return;
      const file = path.join(split.srcDir, 'messages', 'en.ts');
      const en = await enOf((await transformWithOxc(readFileSync(file, 'utf8'), file)).code);
      const s = splitApp(split.srcDir, split.entries, (f) => split.entryAlso.test(f), Object.keys(en), (k) => JSON.stringify(en[k]));
      // A group's id is its lazily loaded modules, named from app/src.
      const names = new Map([...s.groups.keys()].map((id) => [id, id.split('+').map((f) => path.relative(split.srcDir, f)).join('+')]));
      plan = { split: s, en, names, positional: positionalParams(s.calls, s.ids, (k) => en[k]!) };
    },
    resolveId(id) {
      return id.startsWith(WORDS) ? `\0${id}` : null;
    },
    load(id) {
      if (plan === null || !id.startsWith(`\0${WORDS}`)) return null;
      const name = id.slice(WORDS.length + 1);
      const group = [...plan.names].find(([, n]) => n === name)?.[0];
      if (group === undefined || split === undefined) return null;
      return { code: wordsModule(only(plan.en, plan.split.groups.get(group)!), path.join(split.srcDir, 'messages', 'en.ts'), numbersOf(plan.split, group, plan.positional)), map: null };
    },
    async transform(code, id) {
      const file = id.split('?')[0]!;
      if (file.endsWith(EN)) {
        applied = true;
        const en = await enOf(code);
        if (plan === null) return { code: catalogueModule(en), map: null };
        if (JSON.stringify(Object.keys(en).sort()) !== JSON.stringify(Object.keys(plan.en).sort())) {
          this.error('app/src/messages/en.ts changed during the build (web/scripts/catalogue-tree.ts)');
        }
        return { code: catalogueModule(only(en, plan.split.core), numbersOf(plan.split, '', plan.positional)), map: null };
      }
      if (plan === null || split === undefined || !/\.tsx?$/.test(file) || !file.startsWith(split.srcDir + path.sep) || file.startsWith(messages)) return null;
      if (!plan.split.reached.has(file)) {
        this.error(`${file}: the build loads it, but the catalogue's split never reached it from the app's entries (web/scripts/catalogue-split.ts)`);
      }
      let numbered: string;
      try {
        numbered = numberedKeys(file, code, plan.split.ids, plan.positional, plan.split.typed.has(file));
      } catch (e) {
        this.error((e as Error).message);
      }
      const groups = plan.split.modules.get(file);
      if (groups === undefined) return numbered === code ? null : { code: numbered, map: null };
      const names = plan.names;
      return { code: `${groups.map((g) => `import ${JSON.stringify(WORDS + names.get(g)!)};\n`).join('')}${numbered}`, map: null };
    },
    generateBundle() {
      if (!applied) this.error('the build loaded no app/src/messages/en.ts: where is the catalogue now? (web/scripts/catalogue-tree.ts)');
    },
  };
}
