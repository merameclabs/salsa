// A Start that is one run however often it is sent (once.ts), against a server that keeps keys and
// one from before them.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ApiError, type Run, type RunRequest } from '@salsa/api';

import { Once } from './once.ts';

const ASKED: RunRequest = { target: 'web-1', task: 'Count the lines.' };
const OTHER: RunRequest = { ...ASKED, task: 'Count the words.' };
const LOST = new TypeError('Failed to fetch');
const AWAY = new ApiError(503, 'store_away', 'try again', true, null);
const FULL = new ApiError(400, 'invalid_request', 'you have 16 runs going', false, null);
const NO_KEY = new ApiError(400, 'invalid_request', 'a member breaks its rule', false, [{ in: 'body', name: '/start_key', detail: "isn't a member of RunRequest" }]);

/** A server that answers with `answers` in turn, then with a run; `keys` are those it was sent. */
function server(...answers: Error[]) {
  const keys: (string | undefined)[] = [];
  const create = async (request: RunRequest) => {
    keys.push(request.start_key);
    const answer = answers.shift();
    if (answer !== undefined) throw answer;
    return { id: `ru-${keys.length}` } as Run;
  };
  return { keys, create };
}

test('the same Start after no answer has the same key, and another has its own', async () => {
  const once = new Once();
  const { keys, create } = server(LOST, AWAY);
  await assert.rejects(once.start(ASKED, create), LOST);
  assert.equal(once.doubt, 'safe');
  // A refusal that comes before the key is looked for settles nothing.
  await assert.rejects(once.start(ASKED, create), AWAY);
  assert.equal(once.doubt, 'safe');
  assert.equal(once.leaves(ASKED), false);
  assert.equal(once.leaves(OTHER), true);
  await once.start(ASKED, create);
  assert.equal(once.doubt, 'none');
  await once.start(ASKED, create);
  await once.start(OTHER, create);
  assert.match(keys[0]!, /^app-[0-9a-f]{32}$/);
  assert.deepEqual(keys.slice(0, 3), [keys[0], keys[0], keys[0]]);
  assert.equal(new Set(keys).size, 3);
});

test('a refusal of what was asked for leaves nothing in doubt', async () => {
  const once = new Once();
  const { create } = server(LOST, FULL);
  await assert.rejects(once.start(ASKED, create), LOST);
  await assert.rejects(once.start(ASKED, create), FULL);
  assert.equal(once.doubt, 'none');
  assert.equal(once.leaves(OTHER), false);
});

test('a server from before keys gets the Start without one, unless one went unanswered', async () => {
  const once = new Once();
  const old = server(NO_KEY);
  assert.equal((await once.start(ASKED, old.create)).id, 'ru-2');
  assert.equal(old.keys[1], undefined);
  assert.equal(once.doubt, 'none');
  // An earlier one may have started it: nothing more is sent, and the doubt can't be settled.
  const mixed = server(LOST, NO_KEY);
  await assert.rejects(once.start(ASKED, mixed.create), LOST);
  await assert.rejects(once.start(ASKED, mixed.create), /no answer came to an earlier start/);
  assert.equal(mixed.keys.length, 2);
  assert.equal(once.doubt, 'unsafe');
  // Nor when the one without a key had no answer.
  once.forget();
  await assert.rejects(once.start(ASKED, server(NO_KEY, LOST).create), LOST);
  assert.equal(once.doubt, 'unsafe');
});

test('an answer that comes after a sign-out says nothing of the next Start', async () => {
  const once = new Once();
  let fail = (_: Error) => {};
  const first = once.start(ASKED, () => new Promise<Run>((_, no) => (fail = no)));
  once.forget();
  await once.start(ASKED, server().create);
  fail(LOST);
  await assert.rejects(first, LOST);
  assert.equal(once.doubt, 'none');
});
