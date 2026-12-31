// The class names the app's build writes short (short-classes.ts): which classes get a short
// name and which keep theirs, and the style sheet and the views rewritten to the same names.

import assert from 'node:assert/strict';
import path from 'node:path';
import { test } from 'node:test';

import { type ClassUses, classParts, classesOf, noUses, readClassUses, readSources, shortClasses, withClassesRenamed, withShortClasses } from './short-classes.ts';

/** How the modules `sources` (by file name, all of one package) name classes. */
function usesOf(sources: Record<string, string>): ClassUses {
  const uses = noUses();
  for (const [file, code] of Object.entries(sources)) readClassUses(file, code, uses, 'app');
  classParts(uses);
  return uses;
}

/** The short names for the sheet `css` and the modules `sources`, with `named` the words of the
 * tests and tools. */
function mapOf(css: string, sources: Record<string, string>, named: string[] = []): Map<string, string> {
  return shortClasses(classesOf(css), usesOf(sources), new Set(named));
}

const rules = (...names: string[]): string => names.map((name) => `.${name} { color: red; }`).join('\n');

test('a class that only a literal class="…" names is short, the most written first', () => {
  const css = `${rules('page-head', 'page-body')}\n.page-body > .page-body-note, .page-body:hover { margin: 0; }`;
  const map = mapOf(css, { 'a.tsx': 'export const A = () => <div class="page-head"><p class="page-body page-body-note" /><p class="page-body" /></div>;' });
  assert.deepEqual([...map], [
    ['page-body', '_a'],
    ['page-body-note', '_b'],
    ['page-head', '_c'],
  ]);
});

test('a class keeps its name when a string, a template or a choice of the sources names it', () => {
  const css = rules('row-open', 'row-shut', 'row-busy', 'row-picked', 'row-plain', 'row-found');
  const map = mapOf(css, {
    'a.tsx': `
      export const A = ({ open, busy }) => <ul>
        <li class="row-open row-shut row-busy row-picked row-plain row-found" />
        <li class={open ? 'row-open' : 'row-shut'} />
        <li class={\`row-plain \${busy ? 'row-busy' : ''}\`} />
      </ul>;`,
    'b.ts': "export const pick = (el: Element) => { el.classList.toggle('row-picked'); return el.closest('.row-found'); };",
  });
  assert.deepEqual([...map.keys()], []);
});

test('a class keeps its name when a part that becomes a class could build it', () => {
  const css = rules('run-ended', 'run-list', 'pill-good', 'pill-row', 'tone-warm', 'wide-cell', 'card-head', 'list-head');
  const map = mapOf(css, {
    // A template in a class, a prop that a class reads, a variable that a class reads, a `+`.
    'a.tsx': `
      const tone = (warm: boolean) => 'tone-' + (warm ? 'warm' : 'cold');
      export const Pill = (props) => <span class={\`pill-\${props.kind}\`} />;
      export const A = ({ state, size, needs }) => {
        const cell = size + '-cell';
        return <div class="run-ended run-list pill-good pill-row tone-warm wide-cell card-head list-head">
          <p class={\`run-\${state}\`} /><Pill kind="good" /><p class={tone(true)} /><p className={cell} />
          <p class={\`card\${needs ? ' needs' : ''}\`} />
        </div>;
      };`,
  });
  // `card` stands whole in its template (what follows it is nothing or begins with a space), so
  // it is no part: `card-head` is short. So is `list-head`, which no part begins or ends.
  assert.deepEqual([...map.keys()].sort(), ['card-head', 'list-head']);
});

test('a template that is no class makes no part', () => {
  const map = mapOf(rules('user-name'), { 'a.tsx': 'export const A = ({ id }) => <a class="user-name" href={`user-${id}`} />;' });
  assert.deepEqual([...map.keys()], ['user-name']);
});

test("a class keeps its name when a test or a tool names it, when no literal names it, and when it is short already", () => {
  const css = rules('run-row', 'run-cell', 'xterm-rows', 'big');
  const map = mapOf(css, { 'a.tsx': 'export const A = () => <div class="run-row run-cell big not-in-the-sheet" />;' }, ['run-row', 'locator']);
  assert.deepEqual([...map], [['run-cell', '_a']]);
});

test('a short name that something already names is skipped', () => {
  const css = rules('page-head', 'page-body', '_a');
  const map = mapOf(css, { 'a.tsx': 'export const A = () => <div class="page-head page-body" data-mark="_c" />;' }, ['_b']);
  assert.deepEqual([...map.values()], ['_d', '_e']);
});

test('the style sheet has the short names in its selectors and nowhere else', () => {
  const css = `/* .page-head is the top */
@media (min-width: 30.5rem) {
  .page-head, .page-body:not(.page-head) > a.page-head::before { content: ".page-head { }"; margin: .5rem; }
}
@keyframes page-head { 50.5% { opacity: .5; } }
.page-head-more:is(.page-head, .other) { animation: page-head 1s; background: url(page-head.png); }`;
  const map = new Map([['page-head', '_a'], ['page-body', '_b']]);
  assert.equal(
    withClassesRenamed(css, (name) => map.get(name) ?? null),
    `/* .page-head is the top */
@media (min-width: 30.5rem) {
  ._a, ._b:not(._a) > a._a::before { content: ".page-head { }"; margin: .5rem; }
}
@keyframes page-head { 50.5% { opacity: .5; } }
.page-head-more:is(._a, .other) { animation: page-head 1s; background: url(page-head.png); }`,
  );
  assert.deepEqual([...classesOf(css)], [['page-head', 4], ['page-body', 1], ['page-head-more', 1], ['other', 1]]);
});

test("a view has the short names in each literal class, and nothing else of it changes", () => {
  const map = new Map([['page-head', '_a'], ['page-body', '_b']]);
  const code = `export const A = ({ open }) => <div class="page-head  kept page-body" title="page-head" data-testid="page-body">
  page-head <p class={open ? 'page-head' : 'page-body'} /><Card class='page-body' /><p class="café page-head" />
</div>;`;
  assert.equal(
    withShortClasses('a.tsx', code, map),
    `export const A = ({ open }) => <div class="_a  kept _b" title="page-head" data-testid="page-body">
  page-head <p class={open ? 'page-head' : 'page-body'} /><Card class='_b' /><p class="café page-head" />
</div>;`,
  );
  assert.equal(withShortClasses('b.tsx', 'export const B = () => <p class="kept" />;', map), null);
});

test("the app's own classes: each short name is one class's, and none is a name anything else has", () => {
  const web = path.join(import.meta.dirname, '..');
  const packages = ['app', 'packages/client', 'packages/elements', 'packages/api'].map((dir) => path.join(web, dir, 'src'));
  const { classes, uses, named } = readSources(packages, [path.join(web, 'tests'), path.join(web, '..', 'tools'), path.join(web, '..', 'checks')]);
  const map = shortClasses(classes, uses, named);
  assert.ok(map.size > 100, `${map.size} classes are short`);
  assert.equal(new Set(map.values()).size, map.size);
  for (const [name, to] of map) {
    assert.match(to, /^_[a-z]+$/);
    assert.ok(!classes.has(to) && !uses.told.has(to) && !named.has(to), `${to} is new`);
    assert.ok(uses.literal.has(name) && !uses.told.has(name) && !named.has(name), `${name} is named only in a literal class`);
  }
});
