// Navigation's focus (navigate.ts): each navigation tells its listeners where its own focus goes,
// and Back and Forward the heading. It was one value that the next `go` overwrote before the shell
// read it.

import assert from 'node:assert/strict';
import { test } from 'node:test';

const here = { pathname: '/app/', search: '' };
const popped = new Set<() => void>();
Object.defineProperty(globalThis, 'location', { value: here, configurable: true });
Object.defineProperty(globalThis, 'window', {
  value: {
    addEventListener: (type: string, f: () => void) => type === 'popstate' && popped.add(f),
    removeEventListener: (type: string, f: () => void) => type === 'popstate' && popped.delete(f),
  },
  configurable: true,
});
Object.defineProperty(globalThis, 'history', {
  value: { pushState: (_: unknown, __: string, url: string) => (here.pathname = url), replaceState: (_: unknown, __: string, url: string) => (here.pathname = url) },
  configurable: true,
});

const { go, onNavigate } = await import('./navigate.ts');

test("each navigation tells its own focus, whatever the next one's", () => {
  const told: string[] = [];
  const stop = onNavigate((focus) => told.push(`${here.pathname} ${focus}`));
  go('/app/targets/a', { replace: true, focus: 'keep' });
  go('/app/targets/b', { replace: true, focus: 'keep' });
  go('/app/');
  go('/app/', { focus: 'search' });
  stop();
  assert.deepEqual(told, ['/app/targets/a keep', '/app/targets/b keep', '/app/ heading', '/app/ search']);
});

test('Back and Forward put the focus on the heading, and a listener stopped hears nothing', () => {
  const told: string[] = [];
  const stop = onNavigate((focus) => told.push(focus));
  go('/app/targets/a', { focus: 'keep' });
  for (const back of popped) back();
  stop();
  for (const back of popped) back();
  go('/app/');
  assert.deepEqual(told, ['keep', 'heading']);
  assert.equal(popped.size, 0);
});
