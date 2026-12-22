// This browser's notifications at a sign-out: the subscription ends at the server,
// by the id the server gives it, and in the browser, whatever the server answered; and one the server
// doesn't list as the caller's ends in the browser. An iPhone's or iPad's
// Safari outside the Home Screen is told apart.

import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';

import { endUnlisted, forget, listedIds, outsideHomeScreen, subscriptionId } from './notify.ts';

const ENDPOINT = 'https://push.example/wpush/v2/abc';

test("a subscription's id is the server's: ps- and 24 hex digits of its endpoint's SHA-256", async () => {
  const id = await subscriptionId(ENDPOINT);
  assert.equal(id, `ps-${createHash('sha256').update(ENDPOINT).digest('hex').slice(0, 24)}`);
  assert.match(id, /^ps-[0-9a-f]{24}$/);
});

test("a sign-out ends the browser's subscription at the server, then in the browser, whatever the server answered", async () => {
  for (const answer of [() => Promise.resolve(), () => Promise.reject(new Error('401')), () => Promise.reject(new TypeError('offline'))]) {
    const did: string[] = [];
    const sub = {
      endpoint: ENDPOINT,
      unsubscribe: () => {
        did.push('unsubscribe');
        return Promise.resolve(true);
      },
    };
    await forget(sub, (id) => {
      did.push(`remove ${id}`);
      return answer();
    });
    assert.deepEqual(did, [`remove ${await subscriptionId(ENDPOINT)}`, 'unsubscribe']);
  }
});

test("the server's list of the caller's subscriptions is read to its last page", async () => {
  const pages: Record<string, { items: { id: string }[]; next_cursor: string | null }> = {
    '': { items: [{ id: 'ps-a' }, { id: 'ps-b' }], next_cursor: 'c1' },
    c1: { items: [{ id: 'ps-c' }], next_cursor: 'c2' },
    c2: { items: [], next_cursor: null },
  };
  const asked: { limit: number; cursor?: string }[] = [];
  const ids = await listedIds((query) => {
    asked.push(query);
    return Promise.resolve(pages[query.cursor ?? '']!);
  });
  assert.deepEqual([...ids], ['ps-a', 'ps-b', 'ps-c']);
  assert.deepEqual(asked, [{ limit: 200 }, { limit: 200, cursor: 'c1' }, { limit: 200, cursor: 'c2' }]);
});

test("a browser's subscription the server doesn't list as the caller's ends in the browser; one it lists stays", async () => {
  const own = await subscriptionId(ENDPOINT);
  for (const [ids, ends] of [
    [new Set([own]), false],
    [new Set(['ps-000000000000000000000000']), true],
    [new Set<string>(), true],
  ] as const) {
    let unsubscribed = false;
    const sub = {
      endpoint: ENDPOINT,
      unsubscribe: () => {
        unsubscribed = true;
        return Promise.resolve(true);
      },
    };
    assert.equal(await endUnlisted(sub, () => Promise.resolve(ids)), ends);
    assert.equal(unsubscribed, ends);
  }
});

test("a list that fails ends nothing: the browser's subscription stays until the server can say", async () => {
  let unsubscribed = false;
  const sub = {
    endpoint: ENDPOINT,
    unsubscribe: () => {
      unsubscribed = true;
      return Promise.resolve(true);
    },
  };
  await assert.rejects(endUnlisted(sub, () => Promise.reject(new TypeError('offline'))));
  assert.equal(unsubscribed, false);
});

test("only an iPhone's or iPad's Safari outside the Home Screen is outside it", () => {
  // Safari's tab on an iPhone or iPad: `standalone` is false.
  assert.equal(outsideHomeScreen({ standalone: false }), true);
  // The Home Screen app, and every other browser (no `standalone` at all).
  assert.equal(outsideHomeScreen({ standalone: true }), false);
  assert.equal(outsideHomeScreen({}), false);
  assert.equal(outsideHomeScreen({ standalone: undefined }), false);
});
