// What a person typed over a sign-in (kept.ts): in memory while the page only shows its sign-in, in the
// tab's storage as the document goes, for how long, for whom, and never an input's value.

import assert from 'node:assert/strict';
import { beforeEach, mock, test } from 'node:test';

import { ApiError, type Run } from '@salsa/api';

import { forgetKept, keepAcross, nowSignedIn, nowSignedOut, stampSignOut, startKeeping } from './kept.ts';
import { type Draft, awaitStart, doubt, draftOf, keep, start } from './runs/draft.ts';
import { type KeptEdit, heldEdit, keepEdit } from './skills/handoff.ts';

const MINUTE = 60_000;
const typed: Draft = { target: 'web-1', also: [], provider: 'p', skill: 'restart', values: { service: 'mail', password: 'hunter2' }, task: 'Count the lines.' };
const edit: KeptEdit = { skill: 'restart', version: 2, from: { description: 'a' }, texts: { description: 'b' }, words: 'w', questions: [], answers: [], draft: null, after: null };

class Shelf {
  readonly items = new Map<string, string>();
  getItem = (key: string) => this.items.get(key) ?? null;
  setItem = (key: string, value: string) => void this.items.set(key, value);
  removeItem = (key: string) => void this.items.delete(key);
}
let session: Shelf;
let local: Shelf;
let page: EventTarget;

/** The document goes, and the next one starts. */
function leave(): string {
  page.dispatchEvent(new Event('pagehide'));
  return session.items.get('salsa.kept') ?? '';
}
function arrive(): void {
  forgetKept();
  page = new EventTarget();
  startKeeping(page);
}

beforeEach(() => {
  mock.timers.reset();
  mock.timers.enable({ apis: ['Date'], now: 1_000_000_000 });
  session = new Shelf();
  local = new Shelf();
  Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: session });
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: local });
  forgetKept();
  // Someone else before, so that alice's sign-in is a new one.
  nowSignedIn('nobody');
  nowSignedIn('alice');
  arrive();
  draftOf('alice');
  mock.timers.tick(MINUTE);
});

test('a page that only shows its sign-in keeps it in memory, for as long as it takes', () => {
  keep(typed);
  keepEdit(edit);
  nowSignedOut();
  // The views go: neither clears it.
  keepEdit(null);
  mock.timers.tick(10 * 60 * MINUTE);
  assert.equal(session.items.size, 0);
  nowSignedIn('alice');
  assert.deepEqual(draftOf('alice').draft, typed);
  assert.match(draftOf('alice').why, /^Your task is back as you left it\. It hasn’t been started\.$/);
  assert.deepEqual(heldEdit(), edit);
  assert.equal(session.items.size, 0);
});

test('nothing is written while signed in, or when nothing was typed', () => {
  keep(typed);
  assert.equal(leave(), '');
  forgetKept();
  draftOf('alice');
  nowSignedOut();
  assert.equal(leave(), '');
});

test('written as the document goes, without an input’s value, and taken out at once as the next starts', () => {
  keep(typed);
  keepEdit(edit);
  nowSignedOut();
  const kept = leave();
  assert.match(kept, /Count the lines/);
  assert.doesNotMatch(kept, /hunter2|mail/);
  arrive();
  assert.equal(session.items.size, 0);
  nowSignedIn('alice');
  const back = draftOf('alice');
  assert.deepEqual(back.draft, { ...typed, values: { service: '', password: '' } });
  assert.match(back.why, /Fill in again: service, password\./);
  assert.deepEqual(heldEdit(), edit);
});

test('a sign-in that failed keeps it for the next try', () => {
  keep(typed);
  nowSignedOut();
  leave();
  arrive();
  mock.timers.tick(MINUTE);
  leave();
  arrive();
  nowSignedIn('alice');
  assert.equal(draftOf('alice').draft.task, typed.task);
});

for (const [name, minutes, there] of [['29 minutes', 29, true], ['31 minutes', 31, false], ['a clock set back', -5, false]] as const) {
  test(`away for ${name}`, () => {
    keep(typed);
    nowSignedOut();
    leave();
    mock.timers.setTime(Date.now() + minutes * MINUTE);
    arrive();
    assert.equal(session.items.size, 0);
    nowSignedIn('alice');
    assert.equal(draftOf('alice').draft.task, there ? typed.task : '');
  });
}

for (const stored of [false, true]) {
  const how = stored ? 'from storage' : 'from memory';
  test(`another person finds nothing, ${how}, and nor does its own after them`, () => {
    keep(typed);
    keepEdit(edit);
    nowSignedOut();
    if (stored) {
      leave();
      arrive();
    }
    nowSignedIn('bob');
    assert.equal(draftOf('bob').draft.task, '');
    assert.equal(heldEdit(), null);
    nowSignedIn('alice');
    assert.equal(draftOf('alice').draft.task, '');
  });

  test(`a sign-out in another tab ends it, ${how}, before or after this page finds out`, () => {
    for (const before of [true, false]) {
      nowSignedIn('nobody');
      nowSignedIn('alice');
      draftOf('alice');
      keep(typed);
      keepEdit(edit);
      mock.timers.tick(MINUTE);
      if (before) stampSignOut();
      nowSignedOut();
      if (stored) assert.equal(leave() === '', before);
      if (!before) stampSignOut();
      if (stored) arrive();
      mock.timers.tick(MINUTE);
      nowSignedIn('alice');
      assert.equal(draftOf('alice').draft.task, '');
      assert.equal(heldEdit(), null);
      assert.equal(session.items.size, 0);
    }
  });
}

test('without a local storage to say whether there was a sign-out, nothing is kept', () => {
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    get() {
      throw new Error('denied');
    },
  });
  keep(typed);
  nowSignedOut();
  assert.equal(leave(), '');
  nowSignedIn('alice');
  assert.equal(draftOf('alice').draft.task, '');
});

const request = { target: 'web-1', task: typed.task, skill: 'restart', inputs: typed.values };

test('a Start still on its way as the document goes keeps its key: the same one again is the same run', async () => {
  const keys: unknown[] = [];
  keep(typed);
  awaitStart(start(request, (r) => (keys.push(r.start_key), new Promise<Run>(() => {}))), { skill: null, values: {}, targets: [] }, () => ({ why: '', unsure: false }));
  nowSignedOut();
  assert.doesNotMatch(leave(), /hunter2/);
  arrive();
  nowSignedIn('alice');
  assert.match(draftOf('alice').why, /^No answer came, so your task may have started or not\..* Fill in again: service, password\./);
  assert.equal(doubt(), 'safe');
  await start(request, async (r) => (keys.push(r.start_key), {} as Run));
  assert.equal(keys.length, 2);
  assert.equal(keys[0], keys[1]);
});

test('with other inputs typed now, the key is refused, and the next Start has one of its own', async () => {
  const keys: unknown[] = [];
  keep(typed);
  await assert.rejects(start(request, (r) => (keys.push(r.start_key), Promise.reject(new TypeError('cut')))));
  nowSignedOut();
  leave();
  arrive();
  nowSignedIn('alice');
  const other = { ...request, inputs: { ...request.inputs, service: 'web' } };
  const taken = new ApiError(409, 'precondition_failed', 'start_key "x" belongs to run r1, which was asked for something else: send a new key to start another run', false, null);
  await assert.rejects(start(other, (r) => (keys.push(r.start_key), Promise.reject(taken))));
  await start(other, async (r) => (keys.push(r.start_key), {} as Run));
  assert.equal(keys[0], keys[1]);
  assert.notEqual(keys[1], keys[2]);
});

test('a reload onto a new version of the app writes it signed in too', () => {
  keep(typed);
  keepAcross();
  arrive();
  assert.equal(session.items.size, 0);
  assert.equal(draftOf('alice').draft.task, typed.task);
});
