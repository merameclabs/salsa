// The libraries' argument errors, without their words, in the app's build.
//
// @salsa/client and @salsa/elements (and ghostty-web, which the client bundles) check what an
// embedder's code gives them, and refuse a property or an argument they can't take with a
// `TypeError` or a `RangeError` that says what they take (`zoom is fit or 100%, not "x"`). Those
// words are for the developer of a page that calls the libraries wrong; the app, which is typed
// against them, doesn't, and no person reads them: a session's failure is said in the app's own
// words, from its code. They were 0.8 kB of app_js_kb, gzipped. So the app's build leaves out each
// one's message (and what it would have computed for it): the error is still thrown where it was,
// of the same type, with its stack and any `cause`. The packages' own builds, an embedder's page
// and `vite dev` keep the words: this is the app's bundle only.

import type { Plugin } from 'vite';
import { parseSync } from 'vite';

/** The errors whose messages go: a refused argument's. */
const ARGUMENT_ERRORS: ReadonlySet<string> = new Set(['TypeError', 'RangeError']);

interface Node {
  readonly type: string;
  readonly start: number;
  readonly end: number;
  readonly [key: string]: unknown;
}

const isNode = (v: unknown): v is Node => typeof v === 'object' && v !== null && typeof (v as { type?: unknown }).type === 'string';

/**
 * `code` (the module `file`, JavaScript) with each `new TypeError(…)` and `new RangeError(…)`, or
 * the same called without `new`, given no message: a lone message goes, and one before options
 * (`{ cause }`) is `''`. Null when it has none. Throws when the module names either otherwise than
 * to make one, test one (`instanceof`) or read a member of it (it may bind the name itself, and
 * its errors be another's), or doesn't parse.
 */
export function withoutArgumentMessages(code: string, file: string): string | null {
  const parsed = parseSync(file, code);
  if (parsed.errors.length > 0) throw new Error(`${file} doesn't parse: ${parsed.errors[0]!.message} (web/scripts/argument-errors.ts)`);
  const cuts: Array<{ start: number; end: number; text: string }> = [];
  const visit = (node: Node, parent: Node | null, key: string): void => {
    if (node.type === 'Identifier' && ARGUMENT_ERRORS.has(node['name'] as string)) {
      const made = (parent?.type === 'NewExpression' || parent?.type === 'CallExpression') && key === 'callee';
      const tested = parent?.type === 'BinaryExpression' && parent['operator'] === 'instanceof' && key === 'right';
      const member = parent?.type === 'MemberExpression' && key === 'object';
      if (!made && !tested && !member) {
        throw new Error(`${file} names ${node['name'] as string} otherwise than to make or test one: its errors may not be the language's (web/scripts/argument-errors.ts)`);
      }
      if (made) {
        const args = parent['arguments'] as Node[];
        const [first] = args;
        if (first !== undefined && first.type !== 'SpreadElement') {
          // A lone message goes, with all between the call's parentheses (a trailing comma).
          cuts.push(args.length === 1 ? { start: code.indexOf('(', node.end) + 1, end: parent.end - 1, text: '' } : { start: first.start, end: first.end, text: "''" });
        }
      }
    }
    for (const [k, value] of Object.entries(node)) {
      if (Array.isArray(value)) for (const v of value) isNode(v) && visit(v, node, k);
      else if (isNode(value)) visit(value, node, k);
    }
  };
  visit(parsed.program as unknown as Node, null, '');
  if (cuts.length === 0) return null;
  let out = code;
  for (const { start, end, text } of cuts.sort((a, b) => b.start - a.start)) out = out.slice(0, start) + text + out.slice(end);
  return out;
}

/** The Vite plugin: `withoutArgumentMessages` on each module `libraries` names, once it is
 * JavaScript, in a build only. */
export function argumentErrorsTerse(libraries: (id: string) => boolean): Plugin {
  return {
    name: 'salsa-app-argument-errors-terse',
    apply: 'build',
    // After the TypeScript transform: the code is JavaScript.
    enforce: 'post',
    transform(code, id) {
      const file = id.split('?')[0]!;
      if (!libraries(file) || !/\.[cm]?[jt]sx?$/.test(file)) return null;
      try {
        const out = withoutArgumentMessages(code, file);
        return out === null ? null : { code: out, map: null };
      } catch (e) {
        this.error((e as Error).message);
      }
    },
  };
}
