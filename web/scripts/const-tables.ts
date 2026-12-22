// A table of constants read by its members (`export const Mods = { shift: 1, alt: 2 } as const`,
// read as `Mods.alt`) is the sources' enum: the protocol's message types, a key's modifiers, a
// record's kinds. The bundler's minifier writes a constant of its own in place (`const HEAD = 8`),
// but never a table's member: each read stayed `W.SurfaceToCache`, and the table with it. So the
// builds write each read as its value (`(11)`, the minifier takes the parentheses off), and the
// minifier then leaves the table out, as nothing names it: 0.4 kB of app_js_kb, gzipped.
//
// Read from a chunk's code as the bundler rendered it, before it is minified (`renderChunk`), so a
// table one module exports and another reads is one name. A table is a top-level declaration
// whose value is an object of plain `key: literal` pairs (a number, a string, a boolean), and it
// is written out only when every use of its name in the chunk is the read of a member it has:
// - anything else keeps it whole, reads and all: the name bound a second time (a parameter, a
//   local), the object handed on or exported (`Object.keys(T)`, `f(T)`, `export { T }`), a read by
//   index (`T[k]`), of a member it doesn't have (`T.toString`), or a write (`T.a = 1`, `T.a++`,
//   `delete T.a`, `[T.a] = pair`);
// - so a table that is written out was never anything but its members' values: nothing could
//   have changed one, and nothing else of that name is in the chunk for a read to mean. (A chunk
//   that calls `eval` could name one in a string: it is left as it is.)
//
// A build with source maps is left as it is too: this moves the code after a read.

import { parseSync, type Plugin } from 'vite';

type Node = { type: string; start: number; end: number; [key: string]: unknown };

const isNode = (v: unknown): v is Node => typeof v === 'object' && v !== null && typeof (v as { type?: unknown }).type === 'string';

/** Where a name is a property's or a label's, not a variable's: `parent`'s `key` child. */
function isName(parent: Node, key: string): boolean {
  switch (parent.type) {
    case 'MemberExpression':
      return key === 'property' && parent['computed'] !== true;
    case 'Property':
    case 'MethodDefinition':
    case 'PropertyDefinition':
    case 'AccessorProperty':
      return key === 'key' && parent['computed'] !== true && parent['shorthand'] !== true;
    case 'LabeledStatement':
    case 'BreakStatement':
    case 'ContinueStatement':
      return key === 'label';
    case 'ExportSpecifier':
      return key === 'exported';
    case 'ImportSpecifier':
      return key === 'imported';
    default:
      return false;
  }
}

/** A table's value as the code writes it, or null when `node` isn't one a table may hold. */
function literal(node: Node, code: string): string | null {
  const plain = (n: Node, ...types: string[]) => n.type === 'Literal' && types.includes(typeof n['value']);
  if (plain(node, 'number', 'string', 'boolean')) return code.slice(node.start, node.end);
  if (node.type === 'UnaryExpression' && node['operator'] === '-' && plain(node['argument'] as Node, 'number')) return code.slice(node.start, node.end);
  return null;
}

/** The top-level tables of `program`: each one's name, and its members' values as written. */
function tablesOf(program: Node, code: string): Map<string, Map<string, string>> {
  const tables = new Map<string, Map<string, string>>();
  for (const statement of program['body'] as Node[]) {
    if (statement.type !== 'VariableDeclaration') continue;
    for (const declarator of statement['declarations'] as Node[]) {
      const id = declarator['id'] as Node;
      const init = declarator['init'];
      if (id.type !== 'Identifier' || !isNode(init) || init.type !== 'ObjectExpression') continue;
      const members = new Map<string, string>();
      const whole = (init['properties'] as Node[]).every((p) => {
        if (p.type !== 'Property' || p['kind'] !== 'init' || p['computed'] === true || p['method'] === true || p['shorthand'] === true) return false;
        const key = p['key'] as Node;
        const name = key.type === 'Identifier' ? key['name'] : key.type === 'Literal' && typeof key['value'] === 'string' ? key['value'] : null;
        const value = literal(p['value'] as Node, code);
        if (typeof name !== 'string' || name === '__proto__' || value === null) return false;
        members.set(name, value);
        return true;
      });
      if (whole && members.size > 0) tables.set(id['name'] as string, members);
    }
  }
  return tables;
}

/**
 * `code` (a chunk, before it is minified) with each read of a member of a table of constants
 * written as the member's value in parentheses, and the names of the tables it wrote out so (the
 * top of this file says which those are). The tables themselves stay: nothing names them any
 * more, so the minifier leaves them out. Throws when the code doesn't parse.
 */
export function withTablesInlined(code: string, file = 'chunk.js'): { code: string; tables: string[] } {
  const parsed = parseSync(file, code);
  if (parsed.errors.length > 0) throw new Error(`${file} doesn't parse: ${parsed.errors[0]!.message} (web/scripts/const-tables.ts)`);
  const program = parsed.program as unknown as Node;
  const tables = tablesOf(program, code);
  if (tables.size === 0) return { code, tables: [] };
  const declared = new Map<string, number>();
  const reads = new Map<string, Array<{ start: number; end: number; text: string }>>();
  const kept = new Set<string>();
  let evals = false;
  // `written`: `node` is what an assignment, an update or a `delete` writes, or a pattern's part.
  const visit = (node: Node, parent: Node | null, key: string, written: boolean) => {
    if (node.type === 'Identifier' && parent !== null && tables.has(node['name'] as string) && !isName(parent, key)) {
      const name = node['name'] as string;
      const property = parent.type === 'MemberExpression' && key === 'object' && parent['computed'] !== true ? (parent['property'] as Node) : null;
      const value = property?.type === 'Identifier' ? tables.get(name)!.get(property['name'] as string) : undefined;
      if (parent.type === 'VariableDeclarator' && key === 'id') declared.set(name, (declared.get(name) ?? 0) + 1);
      // `written` here is the read's own (`T.a = 1`): the member expression is this node's parent.
      else if (value === undefined || written) kept.add(name);
      else reads.set(name, [...(reads.get(name) ?? []), { start: parent.start, end: parent.end, text: `(${value})` }]);
    }
    if (node.type === 'Identifier' && node['name'] === 'eval') evals = true;
    for (const [k, v] of Object.entries(node)) {
      for (const child of Array.isArray(v) ? v : [v]) {
        if (!isNode(child)) continue;
        const target =
          ((node.type === 'AssignmentExpression' || node.type === 'ForInStatement' || node.type === 'ForOfStatement') && k === 'left') ||
          node.type === 'UpdateExpression' ||
          (node.type === 'UnaryExpression' && node['operator'] === 'delete');
        const part =
          written &&
          (node.type === 'ArrayPattern' ||
            node.type === 'ObjectPattern' ||
            node.type === 'RestElement' ||
            (node.type === 'Property' && k === 'value') ||
            (node.type === 'AssignmentPattern' && k === 'left'));
        // A member expression hands what is written of it to its object: `T.a = 1` writes `T.a`,
        // and `list[T.a] = 1` only reads it.
        const ofMember = written && node.type === 'MemberExpression' && k === 'object';
        visit(child, node, k, target || part || ofMember);
      }
    }
  };
  visit(program, null, '', false);
  if (evals) return { code, tables: [] };
  const out: string[] = [];
  const cuts: Array<{ start: number; end: number; text: string }> = [];
  for (const name of tables.keys()) {
    if (kept.has(name) || declared.get(name) !== 1 || !reads.has(name)) continue;
    out.push(name);
    cuts.push(...reads.get(name)!);
  }
  let text = code;
  for (const { start, end, text: value } of cuts.sort((a, b) => b.start - a.start)) text = text.slice(0, start) + value + text.slice(end);
  return { code: text, tables: out };
}

/** The Vite plugin: each chunk's tables of constants written out, before the chunk is minified. */
export function constTablesInlined(): Plugin {
  return {
    name: 'salsa-const-tables-inlined',
    apply: 'build',
    renderChunk(code, chunk, options) {
      if (options.sourcemap) return null;
      let out: ReturnType<typeof withTablesInlined>;
      try {
        out = withTablesInlined(code, chunk.fileName);
      } catch (e) {
        this.error((e as Error).message);
      }
      return out.tables.length === 0 ? null : { code: out.code, map: null };
    },
  };
}
