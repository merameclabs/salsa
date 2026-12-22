// The props the app's JSX names most, written short in its build: each JSX attribute that
// app/src/short-props.ts's `SHORT_PROPS` names (`data-testid`, `class`, a component's `testId`…), on
// any element, is named by its letter there, and the hook that file sets on Preact names it in full
// again as the element is made, on any element: so each prop is named as its source named it,
// whether a tag or a component takes it.
//
// An attribute that a spread follows on its element keeps its name: the spread's own of that name
// wins there, as it did. A source that names an attribute by a short name fails the build.

import { parseSync, type Plugin } from 'vite';

import { SHORT_PROPS } from '../app/src/short-props.ts';

interface Node {
  readonly type: string;
  readonly start: number;
  readonly end: number;
  readonly [key: string]: unknown;
}

const isNode = (v: unknown): v is Node => typeof v === 'object' && v !== null && typeof (v as { type?: unknown }).type === 'string';

/** Each short name by its prop's. */
const SHORT: ReadonlyMap<string, string> = new Map([...SHORT_PROPS].map(([short, name]) => [name, short]));

/** `code` (the JSX module `file`) with each attribute that `SHORT_PROPS` names, and no spread
 * follows on its element, named short; null when it has none. Throws when an element has an
 * attribute named by a short name, or the module doesn't parse. */
export function withShortProps(file: string, code: string): string | null {
  const parsed = parseSync(file, code);
  if (parsed.errors.length > 0) throw new Error(`${file} doesn't parse: ${parsed.errors[0]!.message} (web/scripts/short-props.ts)`);
  const cuts: Array<{ start: number; end: number; text: string }> = [];
  const visit = (node: Node): void => {
    if (node.type === 'JSXOpeningElement') {
      const attributes = node['attributes'] as Node[];
      attributes.forEach((attribute, i) => {
        const name = attribute['name'] as Node | undefined;
        if (attribute.type !== 'JSXAttribute' || name?.type !== 'JSXIdentifier') return;
        const named = name['name'] as string;
        if (SHORT_PROPS.has(named)) throw new Error(`${file} names an attribute ${named}, a short name of the app's build (web/scripts/short-props.ts)`);
        const short = SHORT.get(named);
        if (short !== undefined && !attributes.slice(i + 1).some((a) => a.type === 'JSXSpreadAttribute')) cuts.push({ start: name.start, end: name.end, text: short });
      });
    }
    for (const value of Object.values(node)) {
      if (Array.isArray(value)) for (const v of value) isNode(v) && visit(v);
      else if (isNode(value)) visit(value);
    }
  };
  visit(parsed.program as unknown as Node);
  if (cuts.length === 0) return null;
  let out = code;
  for (const { start, end, text } of cuts.sort((a, b) => b.start - a.start)) out = out.slice(0, start) + text + out.slice(end);
  return out;
}

/** The Vite plugin: `withShortProps` on each `.tsx` module of the app, before the JSX
 * transform, in a build only. */
export function shortProps(): Plugin {
  return {
    name: 'salsa-app-short-props',
    apply: 'build',
    enforce: 'pre',
    transform(code, id) {
      const file = id.split('?')[0]!;
      if (!file.endsWith('.tsx') || file.includes('/node_modules/')) return null;
      try {
        const out = withShortProps(file, code);
        return out === null ? null : { code: out, map: null };
      } catch (e) {
        this.error((e as Error).message);
      }
    },
  };
}
