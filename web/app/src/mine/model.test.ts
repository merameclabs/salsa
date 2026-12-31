// Your agents' words and rules, and the consent page's.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { ConnectedApp } from '@salsa/api';

import { type ConsentAnswer, allowBody, draftErrors, initialTargets, killedText, kindText, loadText, stateText, toolsOf, withUnreached } from './model.ts';

const draft = { name: 'nightly', tools: ['shell_run'], targets: ['dev-ssh'], ttl: '3600' };

test("a token's draft needs a name of 1 to 64 characters, a tool and a target", () => {
  assert.deepEqual(draftErrors(draft), {});
  assert.deepEqual(draftErrors({ ...draft, name: 'é'.repeat(64) }), {});
  for (const name of ['', '   ', 'a'.repeat(65), 'tab\there']) {
    assert.deepEqual(Object.keys(draftErrors({ ...draft, name })), ['name'], JSON.stringify(name));
  }
  assert.deepEqual(Object.keys(draftErrors({ ...draft, tools: [], targets: [] })), ['tools', 'targets']);
});

test("the tools go in the tools' order, and only tools", () => {
  assert.deepEqual(toolsOf(['fs_read', 'nope', 'shell_run']), ['shell_run', 'fs_read']);
});

test("a row's load, a kill's outcome, and its state say who killed it when it wasn't the person", () => {
  assert.equal(loadText(1, 0), '1 session · 0 running commands');
  assert.equal(killedText('nightly', 2, 1), 'Killed nightly: 2 sessions closed, 1 running command stopped.');
  const at = (s: string) => `at ${s}`;
  assert.equal(stateText(null, at), 'Active');
  const kill = { kill: 3, at: 'T', by: 'u-1', by_who: 'alice@example.test', reason: '', liftable: true };
  assert.equal(stateText(kill, at), 'Killed at T');
  assert.equal(stateText({ ...kill, liftable: false, by_who: 'root@example.test' }, at), 'Killed at T by root@example.test: only an admin can lift it');
});

const answer: ConsentAnswer = {
  state: 'consent',
  client: { client_id: 'app-b', kind: 'registered', name: 'App B', host: null, redirect_host: 'app-b.example', loopback: false },
  assurance: 'registered',
  user: { email: 'alice@example.test' },
  targets: ['dev-ssh', 'lab-ssh', 'ops-ssh'],
  scope: 'mcp',
};

/** A connected app of `client_id` with `targets`. */
function grant(client_id: string, targets: string[] | null): ConnectedApp {
  return {
    id: 'g-1', client_id, name: client_id, kind: 'registered', assurance: 'registered', created_at: 'T', last_used_at: null,
    targets, agent: 'a', sessions: 0, jobs: 0, killed: null, etag: '"e"',
  };
}

test("every target starts checked, or a narrowed grant's of this app, among those offered", () => {
  assert.deepEqual(initialTargets(answer, []), ['dev-ssh', 'lab-ssh', 'ops-ssh']);
  assert.deepEqual(initialTargets(answer, [grant('app-b', null)]), ['dev-ssh', 'lab-ssh', 'ops-ssh']);
  assert.deepEqual(initialTargets(answer, [grant('other', ['dev-ssh'])]), ['dev-ssh', 'lab-ssh', 'ops-ssh']);
  assert.deepEqual(initialTargets(answer, [grant('app-b', ['ops-ssh', 'gone-ssh', 'dev-ssh'])]), ['dev-ssh', 'ops-ssh']);
});

test('an allow narrows only when a box is unchecked', () => {
  assert.deepEqual(allowBody(answer.targets, answer.targets), { decision: 'allow' });
  assert.deepEqual(allowBody(answer.targets, ['lab-ssh']), { decision: 'allow', targets: ['lab-ssh'] });
  assert.deepEqual(allowBody([], []), { decision: 'allow' });
});

test("an app's identity comes from its administrator or its document's host", () => {
  assert.equal(kindText(answer), 'Registered by an admin');
  const cimd: ConsentAnswer = { ...answer, client: { ...answer.client, kind: 'cimd', client_id: 'https://doc.test/c.json', host: 'doc.test' } };
  assert.equal(kindText(cimd), 'Its identity comes from doc.test');
});

// The old page's test of its kill's status line, asked of the app's, which every
// kill of the app's ends in (the person's own agents', an admin's of a principal, a client's grant
// or a connector token).
test("a kill's outcome, and the targets it couldn't reach", () => {
  const killed = killedText('nightly', 2, 1);
  assert.equal(withUnreached(killed, []), 'Killed nightly: 2 sessions closed, 1 running command stopped.');
  assert.equal(withUnreached(killed, ['prod-ssh']), 'Killed nightly: 2 sessions closed, 1 running command stopped. Couldn’t reach prod-ssh.');
  assert.equal(
    withUnreached(killedText('<b>x</b>', 0, 0), ['a', 'b']),
    'Killed <b>x</b>: 0 sessions closed, 0 running commands stopped. Couldn’t reach a, b.',
  );
});
