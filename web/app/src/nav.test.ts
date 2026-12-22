// The side navigation's shape: the layout a width gives, and when it is collapsed.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { NAV_KEYS, collapsedIn, currentLayout, setNav, storedNav } from './nav.ts';

/** The form of a window `width` px wide: what the app reads, through a `matchMedia` that answers
 * the `(min-width: N px)` it asks. */
function layoutAt(width: number): string {
  const matchMedia = (query: string) => {
    const min = /^\(min-width: (\d+)px\)$/.exec(query);
    assert.notEqual(min, null, query);
    return { matches: width >= Number(min![1]) };
  };
  Object.defineProperty(globalThis, 'matchMedia', { value: matchMedia, configurable: true });
  try {
    return currentLayout();
  } finally {
    Reflect.deleteProperty(globalThis, 'matchMedia');
  }
}

test("a window's width gives the navigation its form", () => {
  assert.equal(layoutAt(1280), 'wide');
  assert.equal(layoutAt(1024), 'wide');
  assert.equal(layoutAt(1023), 'narrow');
  assert.equal(layoutAt(768), 'narrow');
  assert.equal(layoutAt(640), 'narrow');
  assert.equal(layoutAt(639), 'phone');
  assert.equal(layoutAt(375), 'phone');
});

test('a wide window starts whole on the pages and collapsed in a session, and keeps a choice for each', () => {
  assert.equal(collapsedIn('wide', 'pages', null), false);
  assert.equal(collapsedIn('wide', 'session', null), true);
  assert.equal(collapsedIn('wide', 'pages', true), true);
  assert.equal(collapsedIn('wide', 'session', false), false);
  assert.equal(collapsedIn('wide', 'session', true), true);
});

test('below a wide window it is always collapsed beside the page, whatever was chosen', () => {
  for (const layout of ['narrow', 'phone'] as const) {
    for (const where of ['pages', 'session'] as const) {
      for (const choice of [null, true, false]) assert.equal(collapsedIn(layout, where, choice), true);
    }
  }
});

test('the choice is kept in localStorage, one for the pages and one for a session', () => {
  const kept = new Map<string, string>();
  const storage = { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v) };
  Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true });
  try {
    assert.equal(storedNav('pages'), null);
    assert.equal(storedNav('session'), null);
    setNav('pages', true);
    assert.equal(kept.get(NAV_KEYS.pages), 'collapsed');
    assert.equal(storedNav('pages'), true);
    assert.equal(storedNav('session'), null);
    setNav('session', false);
    assert.equal(kept.get(NAV_KEYS.session), 'expanded');
    assert.equal(storedNav('session'), false);
    // Anything else there is no choice.
    kept.set(NAV_KEYS.pages, 'sideways');
    assert.equal(storedNav('pages'), null);
    // Storage that refuses: the default, and the choice is shown but not kept.
    Object.defineProperty(globalThis, 'localStorage', {
      value: {
        getItem: () => {
          throw new Error('refused');
        },
        setItem: () => {
          throw new Error('refused');
        },
      },
      configurable: true,
    });
    assert.equal(storedNav('pages'), null);
    setNav('pages', true);
  } finally {
    Reflect.deleteProperty(globalThis, 'localStorage');
  }
});
