// The draft of the form that starts a run (draft.ts): what is kept, for whom, and who hears a Start's answer.

import assert from 'node:assert/strict';
import { beforeEach, test } from 'node:test';

import type { Run } from '@salsa/api';

import { type Draft, type Refusal, awaitStart, draftOf, forget, keep, onLeft, onSaid, sayLeft, showForm, start } from './draft.ts';

const typed: Draft = { target: 'web-1', also: [], provider: 'p', skill: '', values: {}, task: 'Count the lines.' };
const chosen: Draft = { ...typed, task: '' };
const sent = { skill: null, values: {}, targets: ['web-1'] };
const away: Refusal = { why: 'The server is away.', unsure: false };
const why = () => away;
/** The answers' handlers have run. */
const settled = () => new Promise((done) => setTimeout(done, 0));
let said: (Refusal | null)[] = [];

beforeEach(() => {
  forget();
  showForm(null);
  said = [];
  onSaid((words) => said.push(words));
  draftOf('alice');
});

test('typed words stay, choices alone do not, and another person finds none of it', () => {
  keep(chosen);
  assert.equal(draftOf('alice').draft.target, '');
  keep(typed);
  assert.deepEqual(draftOf('alice').draft, typed);
  assert.equal(draftOf('bob').draft.task, '');
  assert.equal(draftOf('alice').draft.task, '');
});

test('a refusal with no form is said over the page, and the next form has it with the draft', async () => {
  keep(typed);
  awaitStart(Promise.reject(new Error()), sent, why);
  assert.equal(draftOf('alice').starting, true);
  await settled();
  assert.deepEqual(draftOf('alice'), { draft: typed, starting: false, why: 'The server is away.' });
  assert.equal(said.at(-1), away);
});

test('a refused skill that asks for no words keeps its choices', async () => {
  awaitStart(Promise.reject(new Error()), sent, why);
  keep({ ...chosen, skill: 'restart' });
  await settled();
  assert.equal(draftOf('alice').draft.skill, 'restart');
});

test('the form shown hears the answer, and a started draft is done with', async () => {
  const heard: string[] = [];
  showForm({ started: (run) => heard.push(run.id), refused: () => heard.push('refused') });
  keep(typed);
  awaitStart(Promise.reject(new Error()), sent, why);
  await settled();
  awaitStart(Promise.resolve({ id: 'ru-1' } as Run), sent, why);
  await settled();
  assert.deepEqual(heard, ['refused', 'ru-1']);
  assert.ok(said.every((words) => words === null));
  assert.deepEqual(draftOf('alice'), { draft: { ...chosen, target: '', provider: '' }, starting: false, why: '' });
});

test('signed out, an answer still on its way is no one else’s', async () => {
  keep(typed);
  awaitStart(Promise.reject(new Error()), sent, why);
  forget();
  draftOf('bob');
  await settled();
  assert.deepEqual(draftOf('bob'), { draft: { ...chosen, target: '', provider: '' }, starting: false, why: '' });
  assert.ok(said.every((words) => words === null));
});

test('signed out and in again as the same person, the old answer touches nothing of the new draft', async () => {
  for (const old of [Promise.reject<Run>(new Error()), Promise.resolve({ id: 'ru-1' } as Run)]) {
    draftOf('alice');
    keep(typed);
    awaitStart(old, sent, why);
    forget();
    draftOf('alice');
    keep({ ...typed, task: 'Another.' });
    await settled();
    assert.deepEqual(draftOf('alice'), { draft: { ...typed, task: 'Another.' }, starting: false, why: '' });
  }
  assert.ok(said.every((words) => words === null));
});

test('a Start with other words after one with no answer says the earlier one, until it is read', async () => {
  const lefts: boolean[] = [];
  onLeft((left) => lefts.push(left));
  const lost = () => Promise.reject<Run>(new Error());
  const request = { target: 'web-1', task: typed.task };
  await start(request, lost).catch(() => {});
  await start(request, lost).catch(() => {});
  assert.deepEqual(lefts, [false]);
  awaitStart(start({ ...request, task: 'Another.' }, async () => ({ id: 'ru-1' }) as Run), sent, why);
  await settled();
  // The one that started doesn't take it back.
  assert.deepEqual(lefts, [false, true]);
  sayLeft(false);
  assert.deepEqual(lefts, [false, true, false]);
});
