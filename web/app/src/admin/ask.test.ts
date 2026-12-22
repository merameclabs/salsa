// The page header's asks (admin/ask.ts): one made before its view listens waits for it on its own
// page, and is dropped when the person goes elsewhere first.

import assert from 'node:assert/strict';
import { test } from 'node:test';

const here = { pathname: '/app/admin/agents/providers', search: '' };
Object.defineProperty(globalThis, 'location', { value: here, configurable: true });
Object.defineProperty(globalThis, 'window', { value: { addEventListener: () => undefined, removeEventListener: () => undefined }, configurable: true });
Object.defineProperty(globalThis, 'history', {
  value: { pushState: (_: unknown, __: string, url: string) => (here.pathname = url), replaceState: (_: unknown, __: string, url: string) => (here.pathname = url) },
  configurable: true,
});

const { ask, listen } = await import('./ask.ts');
const { go } = await import('../navigate.ts');

/** How many times the view that listens for 'provider' from now on opens its dialog. */
function opens(): { count: number; stop: () => void } {
  const seen = { count: 0, stop: () => undefined as void };
  seen.stop = listen('provider', () => (seen.count += 1));
  return seen;
}

test('an ask made while its view listens opens it at once', () => {
  go('/app/admin/agents/providers');
  const view = opens();
  ask('provider');
  assert.equal(view.count, 1);
  view.stop();
});

test('an ask made before its view listens opens it when the view comes, on the same page', () => {
  go('/app/admin/agents/providers');
  ask('provider');
  const view = opens();
  assert.equal(view.count, 1);
  view.stop();
  // Once: the next visit opens nothing.
  const again = opens();
  assert.equal(again.count, 0);
  again.stop();
});

test('an ask left behind by a person who went elsewhere opens nothing on a later visit', () => {
  go('/app/admin/agents/providers');
  ask('provider');
  go('/app/targets');
  go('/app/admin/agents/providers');
  const view = opens();
  assert.equal(view.count, 0);
  view.stop();
});

test("an ask for the page the person is going to waits through that navigation (New connector token)", () => {
  go('/app/admin/agents/tokens');
  ask('provider', '/app/mine');
  go('/app/mine');
  const view = opens();
  assert.equal(view.count, 1);
  view.stop();
});
