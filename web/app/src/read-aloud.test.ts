// Read aloud's announcer: a run that comes to need the person
// is said once, by its task's first words; what needed them before, a run a shown panel reads, and
// what they did themselves (a pause, a take-over) are not.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { AgentSession, Run } from '@salsa/api';

import type { Waiting } from './confirms/waiting.ts';
import { needLines, newNeeds } from './read-aloud.ts';

const run = (id: string, more: Partial<Run> = {}): Run => ({
  id,
  task: 'Clean up the old logs on the build server, then say how much room it made',
  target: `ssh-${id}`,
  kind: 'terminal',
  provider: 'claude',
  model: 'claude-opus-5-5',
  state: 'running',
  session: `sh-${id}`,
  sessions: [{ target: `ssh-${id}`, kind: 'terminal', handle: `sh-${id}`, recording: `s-${id}` }],
  waiting: null,
  lapsed: null,
  wait: null,
  tokens: 0,
  budget: 1000,
  skill: null,
  created_at: '2026-12-18T10:00:00Z',
  ended_at: null,
  since: null,
  step: null,
  answer: null,
  summary: null,
  ended_reason: null,
  failed_step: null,
  ...more,
  targets: [more.target ?? `ssh-${id}`],
});

const session = (handle: string, more: Partial<AgentSession> = {}): AgentSession => ({
  handle,
  agent: 'ru-1/for:dev',
  agent_name: 'run',
  target: 'ssh',
  kind: 'ssh',
  created: '2026-12-18T10:00:01Z',
  lease: { state: 'agent', epoch: 0 },
  watch: handle,
  jobs: [],
  request: null,
  suspended: false,
  suspended_reason: null,
  ...more,
});

const ready = (runs: Run[], sessions: AgentSession[] = []): Waiting => ({ state: 'ready', items: [], requests: 0, runs, sessions });

test('a run that comes to wait for a confirmation, a request or a reply is said by its first words, once', () => {
  const before = needLines(ready([run('a'), run('b'), run('c')]));
  const request = { id: 'rq-1', kind: 'login', reason: 'Sign in', state: 'pending', created: '2026-12-18T10:00:02Z', expires_at: null } as const;
  const now = needLines(ready([run('a', { state: 'waiting', waiting: 'ap-1' }), run('b', { state: 'asking' }), run('c', { task: 'Renew the licence' })], [session('sh-c', { request })]));
  assert.deepEqual(newNeeds(before, now, new Set()), [
    'The run “Clean up the old logs on…” waits for you to confirm an action.',
    'The run “Clean up the old logs on…” waits for your reply.',
    'The run “Renew the licence” asks for you.',
  ]);
  // Said once: the next read with the same needs says nothing.
  assert.deepEqual(newNeeds(now, now, new Set()), []);
  // The run's next confirmation is new.
  const next = needLines(ready([run('a', { state: 'waiting', waiting: 'ap-2' })]));
  assert.deepEqual(newNeeds(now, next, new Set()), ['The run “Clean up the old logs on…” waits for you to confirm an action.']);
});

test("what needed the person at the first read, a shown panel's run, a pause and a take-over are said by nothing", () => {
  const waits = ready([run('a', { state: 'waiting', waiting: 'ap-1' })]);
  // The first read (or the poller signed out, or not read yet) is the baseline.
  assert.deepEqual(newNeeds(null, needLines(waits), new Set()), []);
  assert.equal(needLines({ state: 'loading' }), null);
  assert.deepEqual(newNeeds(needLines(ready([])), needLines(waits), new Set(['a'])), []);
  const held = ready([run('a'), run('b')], [session('sh-a', { lease: { state: 'paused', epoch: 1 } }), session('sh-b', { lease: { state: 'person', epoch: 1 } })]);
  assert.deepEqual(newNeeds(needLines(ready([run('a'), run('b')])), needLines(held), new Set()), []);
});
