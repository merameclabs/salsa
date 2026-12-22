// The catalogue and t().

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { en } from './en.ts';
import { has, type MessageKey, t } from './index.ts';

const PLACEHOLDER = /\{([a-z][a-z0-9_]*)\}/g;

test("every message's placeholders are filled, and plurals follow Intl.PluralRules", () => {
  const rules = new Intl.PluralRules('en');
  for (const [key, value] of Object.entries(en) as Array<[MessageKey, (typeof en)[MessageKey]]>) {
    assert.match(key, /^[a-z][a-z0-9-]*(\.[a-z0-9_-]+)+$/, `${key} is dotted lowercase`);
    const forms = typeof value === 'string' ? [value] : [value.one, value.other];
    const names = new Set(forms.flatMap((f) => [...f.matchAll(PLACEHOLDER)].map((m) => m[1] ?? '')));
    if (typeof value !== 'string') {
      assert.deepEqual(Object.keys(value).sort(), ['one', 'other'], key);
      assert.ok(names.has('count'), `${key}'s forms take {count}`);
    }
    // With every param, nothing is left; without one, it throws (outside a production build).
    const params = Object.fromEntries([...names].map((n) => [n, n === 'count' ? 2 : `<${n}>`]));
    const text = t(key, params);
    assert.doesNotMatch(text, PLACEHOLDER, key);
    assert.ok(text.trim().length > 0, key);
    for (const n of names) {
      const { [n]: _, ...without } = params;
      assert.throws(() => t(key, without), new RegExp(n), `${key} without ${n}`);
    }
  }
  for (const count of [0, 1, 2, 7, 21, 1.5]) {
    const form = rules.select(count) === 'one' ? 'one' : 'other';
    assert.equal(t('home.count', { count }), en['home.count'][form].replace('{count}', String(count)));
  }
  assert.equal(t('home.count', { count: 1 }), '1 target shown');
  assert.equal(t('home.count', { count: 3 }), '3 targets shown');
  assert.equal(t('home.none-match', { q: 'zz' }), 'No target matches “zz”.');
  assert.ok(has('error.not_found') && !has('error.nonexistent_code'));
  // A request refused because the server's store is away says so, not its code.
  assert.ok(has('error.store_away') && !t('error.store_away').includes('store_away'));
});

// The admin's pages that set connections up (Connections, its form and
// its New secret dialog, Roles) call them connections throughout; a person's pages call the same
// thing a target. The Targets page is named by its name.
test("the admin's Connections, its form and dialogs, and Roles say connection, never target", () => {
  const admins = (key: string) => key.startsWith('admin.') || key.startsWith('target.') || key.startsWith('roles.');
  for (const [key, value] of Object.entries(en) as Array<[MessageKey, (typeof en)[MessageKey]]>) {
    if (!admins(key)) continue;
    for (const form of typeof value === 'string' ? [value] : [value.one, value.other]) {
      const words = form.replace(/\{targets?\}/g, '').replace(/\bon Targets\b/g, '');
      assert.doesNotMatch(words, /\btargets?\b/i, `${key}: ${form}`);
    }
  }
});
