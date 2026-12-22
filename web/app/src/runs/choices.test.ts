// Home's task box's reads asked as the page starts (runs/choices.ts): the first
// box placed takes them, once; a navigation first, or a long wait, drops them; a read that failed is
// asked again.

import assert from 'node:assert/strict';
import { test } from 'node:test';

const asked: string[] = [];
// The status the providers' read answers (401: signed out).
let providers = 200;

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

globalThis.fetch = ((input: string | URL | Request) => {
  const url = String(input);
  asked.push(url);
  if (url.startsWith('/api/v1/providers'))
    return Promise.resolve(providers === 200 ? json({ items: [{ name: 'p1', model: 'm' }] }) : json({ title: 'Unauthorized', status: providers }, providers));
  // One target asked for alone (usableTargets): `theirs` isn't the person's, `away` never answers.
  if (url === '/api/v1/targets/theirs') return Promise.resolve(json({ title: 'Not Found', status: 404, code: 'not_found' }, 404));
  if (url === '/api/v1/targets/away') return Promise.reject(new TypeError('Failed to fetch'));
  if (url.startsWith('/api/v1/targets/')) return Promise.resolve(json({ name: url.slice('/api/v1/targets/'.length), kind: 'vnc' }));
  if (url.startsWith('/api/v1/targets')) return Promise.resolve(json({ items: [{ name: 't1' }], next_cursor: null }));
  return Promise.resolve(json({ items: [] }));
}) as typeof fetch;
const listeners = new Map<string, () => void>();
Object.assign(globalThis, {
  window: {
    addEventListener: (name: string, f: () => void) => listeners.set(name, f),
    removeEventListener: (name: string) => listeners.delete(name),
  },
  history: { pushState() {}, replaceState() {} },
});

const { EARLY_FRESH_MS, readChoicesEarly, takeEarlyChoices, takeEarlyTargets, usableTargets } = await import('./choices.ts');
const { go } = await import('../navigate.ts');

const settle = async () => {
  for (let i = 0; i < 10; i += 1) await new Promise((r) => setTimeout(r, 0));
};
const reads = (path: string) => asked.filter((url) => url.startsWith(path)).length;

test('the reads asked as the page starts are taken once, with their answer', async () => {
  asked.length = 0;
  readChoicesEarly();
  assert.equal(reads('/api/v1/targets'), 1);
  assert.equal(reads('/api/v1/providers'), 1);
  assert.equal(reads('/api/v1/skills'), 1);
  await settle();
  const taken = takeEarlyChoices();
  assert.ok(taken !== null);
  assert.deepEqual(taken.value?.providers.map((p) => p.name), ['p1']);
  assert.deepEqual(taken.value?.targets.map((x) => x.name), ['t1']);
  assert.equal(takeEarlyChoices(), null, 'a second box reads its own');
  assert.equal(asked.length, 3, 'taking them asks nothing more');
});

test('taken before they answer, the box waits for the reads under way', async () => {
  asked.length = 0;
  readChoicesEarly();
  const taken = takeEarlyChoices();
  assert.ok(taken !== null);
  assert.equal(taken.value, undefined);
  const read = await taken.promise;
  assert.deepEqual(read.providers.map((p) => p.name), ['p1']);
  assert.equal(asked.length, 3);
});

test('a navigation before a box is placed drops them', async () => {
  readChoicesEarly();
  await settle();
  go('/app/runs');
  assert.equal(takeEarlyChoices(), null);
  assert.equal(listeners.has('popstate'), false, 'nothing is left listening');
});

test('an early read that failed (signed out then) is asked again when taken', async () => {
  asked.length = 0;
  providers = 401;
  readChoicesEarly();
  await settle();
  providers = 200;
  const taken = takeEarlyChoices();
  assert.ok(taken !== null);
  assert.equal(taken.value, undefined);
  const read = await taken.promise;
  assert.deepEqual(read.providers.map((p) => p.name), ['p1']);
  assert.equal(reads('/api/v1/providers'), 2);
});

test('an answer older than a box placed much later (Retry after `me` failed) is not taken', async () => {
  readChoicesEarly();
  await settle();
  const now = Date.now;
  Date.now = () => now() + EARLY_FRESH_MS + 1;
  try {
    assert.equal(takeEarlyChoices(), null);
  } finally {
    Date.now = now;
  }
});

test('home\'s list takes the first page the box asked for, once: one page of targets asked for (target-picker-at-thousands)', async () => {
  asked.length = 0;
  readChoicesEarly();
  const page = takeEarlyTargets();
  assert.ok(page !== null);
  assert.deepEqual((await page).items.map((x) => x.name), ['t1']);
  const taken = takeEarlyChoices();
  assert.ok(taken !== null);
  assert.equal((await taken.promise).more, false);
  assert.equal(takeEarlyTargets(), null, 'a second list reads its own');
  assert.equal(reads('/api/v1/targets'), 1);
  assert.ok(
    asked.filter((url) => url.startsWith('/api/v1/targets')).every((url) => !url.includes('cursor')),
    'no page after the first',
  );
});

test('a navigation before home\'s list drops its first page too', async () => {
  readChoicesEarly();
  go('/app/runs');
  assert.equal(takeEarlyTargets(), null);
});

test('a skill\'s targets: those the person may use, in its order, each asked for alone; one the server can\'t say counts (target-picker-at-thousands)', async () => {
  asked.length = 0;
  const usable = await usableTargets(['lab-vnc', 'theirs', 'away', 'dev-vnc']);
  assert.deepEqual(
    usable.map((x) => [x.name, x.kind]),
    [
      ['lab-vnc', 'vnc'],
      ['away', 'ssh'],
      ['dev-vnc', 'vnc'],
    ],
  );
  assert.deepEqual(asked, ['/api/v1/targets/lab-vnc', '/api/v1/targets/theirs', '/api/v1/targets/away', '/api/v1/targets/dev-vnc']);
  assert.ok(!asked.some((url) => url.startsWith('/api/v1/targets?')), 'no list read');
});
