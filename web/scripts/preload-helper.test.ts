// The app's preload helper (preload-helper.ts), run against a document of its own.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { HELPER_ID, preloadHelper, smallPreloadHelper } from './preload-helper.ts';

type Link = { rel: string; href: string; crossOrigin: string | null; onload: (() => void) | null; onerror: (() => void) | null; remove(): void };
type Preload = (load: () => Promise<string>, deps?: string[]) => Promise<string>;
type Thunk = (load: () => Promise<(() => string) | undefined>, deps?: string[]) => Promise<string | undefined>;

/** The helper's module, evaluated with a page at https://salsa.test/app/ that already links `linked`. */
function page(linked: string[] = []): { preload: Preload; thunk: Thunk; head: Link[] } {
  const head: Link[] = [];
  const link = (href: string): Link => {
    const l: Link = { rel: '', href, crossOrigin: null, onload: null, onerror: null, remove: () => void head.splice(head.indexOf(l), 1) };
    return l;
  };
  head.push(...linked.map(link));
  const document = {
    head: { append: (l: Link) => head.push(l) },
    getElementsByTagName: (tag: string) => (tag === 'link' ? [...head] : []),
    // The DOM's `href` is absolute once set; this one resolves it the same way.
    createElement: () => {
      const l = link('');
      let href = '';
      return Object.defineProperty(l, 'href', { get: () => href, set: (v: string) => (href = new URL(v, 'https://salsa.test/app/').href) });
    },
  };
  const location = { href: 'https://salsa.test/app/targets' };
  const code = preloadHelper('/app/').replaceAll('export const ', 'const ') + 'return { preload: __vitePreload, thunk: __vitePreloadThunk };';
  const { preload, thunk } = new Function('document', 'location', code)(document, location) as { preload: Preload; thunk: Thunk };
  return { preload, thunk, head };
}

test('the chunks a lazy view imports are linked as module preloads, each once, before it loads', async () => {
  const { preload, head } = page(['https://salsa.test/app/assets/ds-1.js']);
  const order: string[] = [];
  const loaded = await preload(async () => {
    order.push(`load with ${head.length} links`);
    return 'views';
  }, ['assets/views-2.js', 'assets/ds-1.js', 'assets/intent-3.js']);
  assert.equal(loaded, 'views');
  assert.deepEqual(head.slice(1).map((l) => [l.rel, l.href, l.crossOrigin]), [
    ['modulepreload', 'https://salsa.test/app/assets/views-2.js', ''],
    ['modulepreload', 'https://salsa.test/app/assets/intent-3.js', ''],
  ]);
  assert.deepEqual(order, ['load with 3 links']);
  // Again: nothing more is linked.
  await preload(async () => 'views', ['assets/views-2.js', 'assets/intent-3.js']);
  assert.equal(head.length, 3);
  // No deps at all.
  assert.equal(await preload(async () => 'x'), 'x');
});

test("an import() whose use is written in place has it run once the chunk and its files are in", async () => {
  const { thunk, head } = page();
  const order: string[] = [];
  const used = await thunk(async () => {
    order.push(`load with ${head.length} links`);
    return () => {
      order.push('use');
      return 'used';
    };
  }, ['assets/views-2.js']);
  assert.equal(used, 'used');
  assert.deepEqual(order, ['load with 1 links', 'use']);
  // A load that answers nothing to run is only loaded.
  assert.equal(await thunk(async () => undefined), undefined);
});

test("a stylesheet is waited for before the chunk runs, and one that fails fails the import()", async () => {
  const { preload, head } = page();
  let ran = false;
  const done = preload(async () => {
    ran = true;
    return 'ok';
  }, ['assets/a.css', 'assets/a.js']);
  await Promise.resolve();
  assert.equal(ran, false);
  const css = head.find((l) => l.rel === 'stylesheet')!;
  assert.equal(css.href, 'https://salsa.test/app/assets/a.css');
  css.onload!();
  assert.equal(await done, 'ok');
  assert.equal(ran, true);

  let ranB = false;
  const failed = preload(async () => {
    ranB = true;
    return 'no';
  }, ['assets/b.css']);
  head.at(-1)!.onerror!();
  await assert.rejects(failed, /Unable to preload CSS for https:\/\/salsa\.test\/app\/assets\/b\.css/);
  assert.equal(ranB, false);
  // The failed stylesheet is unlinked, and the import() tried again links it again and waits for it.
  assert.equal(head.some((l) => l.href.endsWith('/b.css')), false);
  const again = preload(async () => 'yes', ['assets/b.css']);
  const b = head.at(-1)!;
  assert.equal(b.href, 'https://salsa.test/app/assets/b.css');
  b.onload!();
  assert.equal(await again, 'yes');
});

test('an import() that needs a stylesheet another is still loading waits for it too', async () => {
  const { preload, head } = page();
  const ran: string[] = [];
  const first = preload(async () => void ran.push('first'), ['assets/a.css']);
  const second = preload(async () => void ran.push('second'), ['assets/a.css', 'assets/b.js']);
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
  assert.deepEqual(ran, []);
  assert.equal(head.filter((l) => l.rel === 'stylesheet').length, 1);
  head.find((l) => l.rel === 'stylesheet')!.onload!();
  await Promise.all([first, second]);
  assert.deepEqual(ran, ['first', 'second']);
});

test("the plugin writes Vite's helper alone, and fails a build that wrote none", () => {
  type Hooks = {
    buildStart(): void;
    transform(code: string, id: string): { code: string } | null;
    generateBundle(this: { error(message: string): never }): void;
  };
  const plugin = smallPreloadHelper('/app/') as unknown as Hooks;
  const build = { error: (message: string): never => { throw new Error(message); } };
  plugin.buildStart();
  assert.equal(plugin.transform('x', '/repo/web/app/src/main.tsx'), null);
  assert.throws(() => plugin.generateBundle.call(build), /wrote no Vite preload helper/);
  assert.deepEqual(plugin.transform('vite', HELPER_ID), { code: preloadHelper('/app/'), map: null });
  plugin.generateBundle.call(build);
});
