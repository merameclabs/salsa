// The props the app's build writes short (short-props.ts), and the hook that names them in full
// again (app/src/short-props.ts): an element is made with the props its source names.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Fragment, createContext, h, options, type VNode } from 'preact';
import { transformSync } from 'rolldown/utils';

import { SHORT_PROPS, namesInFull } from '../app/src/short-props.ts';
import { PRAGMA, PRAGMA_FRAG } from './preact-h.ts';
import { withShortProps } from './short-props.ts';

/** The props of each vnode `source` (a JSX expression, of `Button`, `rest` and `Ctx`) makes, in
 * order, with the build's short names when `short`, and the hook set. */
function made(source: string, short: boolean): Array<Record<string, unknown>> {
  const module = `export default (Button, rest, Ctx) => ${source};\n`;
  const code = short ? (withShortProps('a.tsx', module) ?? module) : module;
  const out = transformSync('a.tsx', code, { jsx: { runtime: 'classic', pragma: PRAGMA, pragmaFrag: PRAGMA_FRAG } });
  assert.deepEqual(out.errors, []);
  const body = out.code.replace('export default ', 'return ');
  const vnodes: Array<Record<string, unknown>> = [];
  const had = options.vnode;
  namesInFull(options);
  const hook = options.vnode;
  options.vnode = (vnode: VNode) => {
    hook!(vnode);
    vnodes.push({ ...(vnode.props as Record<string, unknown>) });
  };
  try {
    const Button = () => null;
    const Ctx = createContext(0);
    new Function(PRAGMA, PRAGMA_FRAG, body)(h, Fragment)(Button, { class: 'spread', 'data-testid': 'spread' }, Ctx);
  } finally {
    options.vnode = had;
  }
  return vnodes.map(({ children: _, ...props }) => props);
}

const JSX = `<>
  <p data-testid="a" class="b" aria-label="c" title="café ’">text</p>
  <Button testId="d" label="e" variant="f" onClick={() => 1} />
  <div class="g" {...rest} data-testid="h" />
  <div data-testid="i" {...rest} aria-hidden="true" />
  <salsa-agent aria-labelledby="j" value="k" />
  <Ctx.Provider value={2}><svg aria-hidden="true"><path d="M0 0" /></svg></Ctx.Provider>
</>`;

test('every element is made with the props its source names, written short or not', () => {
  const plain = made(JSX, false);
  const short = made(JSX, true);
  assert.equal(short.length, plain.length);
  for (const [i, props] of plain.entries()) assert.deepEqual(Object.fromEntries(Object.entries(short[i]!).filter(([, v]) => typeof v !== 'function')), Object.fromEntries(Object.entries(props).filter(([, v]) => typeof v !== 'function')), `element ${i}`);
  assert.equal(typeof short.find((p) => p['label'] === 'e')?.['onClick'], 'function');
});

test('the build writes each prop of the table short on tags and components, but where a spread follows', () => {
  const out = withShortProps('b.tsx', `const x = <>${JSX}</>;`)!;
  assert.match(out, /<p t="a" z="b" l="c" w="café ’">text<\/p>/, 'the offsets are of the text, past a letter outside ASCII');
  assert.match(out, /<Button k="d" a="e" v="f" c=\{\(\) => 1\} \/>/);
  assert.match(out, /<div class="g" \{\.\.\.rest\} t="h" \/>/, "after the spread: short; before it in full, as the spread may name it");
  assert.match(out, /<div data-testid="i" \{\.\.\.rest\} h="true" \/>/, 'before a spread: in full, as the spread may name it');
  assert.match(out, /<path d="M0 0" \/>/);
  assert.equal(withShortProps('c.tsx', 'const y = <p id="x" />;'), null);
});

test('a source that names a prop by a short name fails, and a non-JSX key by one does not', () => {
  assert.throws(() => withShortProps('d.tsx', 'const y = <Since t={1} />;'), /d\.tsx names an attribute t, a short name of the app's build/);
  assert.doesNotThrow(() => withShortProps('e.tsx', 'const y = { t: 1, class: 2 }; const z = <circle r="1" />;'));
});

test("the table's short names are letters, its props each named once, and not key or ref", () => {
  for (const [short, name] of SHORT_PROPS) {
    assert.match(short, /^[A-Za-z]$/);
    assert.ok(!['key', 'ref', 'children'].includes(name), name);
  }
  assert.equal(new Set(SHORT_PROPS.values()).size, SHORT_PROPS.size);
});

test("the hook leaves a text's vnode (Preact makes one as it draws a text), and calls the hook it had", () => {
  const had = options.vnode;
  const seen: unknown[] = [];
  options.vnode = (vnode) => void seen.push(vnode.props);
  namesInFull(options);
  try {
    options.vnode({ type: null, props: 'words' } as unknown as VNode);
    options.vnode({ type: null, props: 3 } as unknown as VNode);
    h('p', { t: 'x' }, 'words');
  } finally {
    options.vnode = had;
  }
  assert.deepEqual(seen, ['words', 3, { 'data-testid': 'x', children: 'words' }]);
});
