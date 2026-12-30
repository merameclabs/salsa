import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Run, RunEvent } from '@salsa/api';

import { t } from '../messages/index.ts';
import { othersOf } from './agent-others.ts';
import { ENDED, MAX_TEXT, endKey, ended, runFor, runOfSession, runWords, sentence, stateKey, stateParams, targetOfSession, taskWords, tooLong } from './agent-model.ts';

const event = (seq: number, kind: RunEvent['kind'], text: string, detail: Record<string, unknown> = {}): RunEvent => ({
  seq,
  at: '2026-11-25T21:00:00.000Z',
  kind,
  text,
  detail,
});

const run = (over: Partial<Run> = {}): Run => ({
  id: 'ru-000000000000000000000001',
  task: 'Type salsa',
  target: 'fake',
  kind: 'desktop',
  provider: 'claude',
  model: 'claude-opus-5-5',
  state: 'running',
  session: null,
  sessions: [],
  waiting: null,
  lapsed: null,
  wait: null,
  tokens: 0,
  budget: 1000,
  skill: null,
  created_at: '2026-11-25T21:00:00Z',
  ended_at: null,
  since: null,
  step: null,
  answer: null,
  summary: null,
  ended_reason: null,
  failed_step: null,
  ...over,
  targets: over.targets ?? [over.target ?? 'fake'],
});

test("a tab shows its target's newest run, and the state in words", () => {
  const runs = [run({ id: 'ru-b', target: 'other' }), run({ id: 'ru-a' }), run({ id: 'ru-old' })];
  assert.equal(runFor(runs, 'fake')?.id, 'ru-a');
  assert.equal(runFor(runs, 'none'), null);
  assert.equal(ended(run()), false);
  assert.equal(ended(run({ state: 'budget' })), true);
  assert.equal(stateKey(run({ state: 'waiting' })), 'agent.state.waiting');
});

test("ux-agent-session-ends: a joined session's run is found by its handle, and its end said in a sentence", () => {
  const second = { target: 'other', kind: 'terminal' as const, handle: 'sh-2', recording: 's-2' };
  const runs = [run({ id: 'ru-a', session: 'sh-1' }), run({ id: 'ru-b', session: 'sh-3', sessions: [second] })];
  assert.equal(runOfSession(runs, 'sh-1')?.id, 'ru-a');
  assert.equal(runOfSession(runs, 'sh-2')?.id, 'ru-b');
  assert.equal(runOfSession(runs, 'sh-9'), null);
  // A run that goes on (asleep, its session closed) says nothing of its end: the session offers Reopen.
  assert.equal(endKey(run({ state: 'sleeping' })), null);
  assert.equal(endKey(run({ state: 'running' })), null);
  for (const state of ENDED) assert.notEqual(endKey(run({ state })), null, state);
  const done = endKey(run({ state: 'done' }));
  assert.equal(done === null ? '' : t(done, { target: 'dev-vnc' }), 'The agent’s run on dev-vnc has ended.');
  const wrong = run({ state: 'done', failed_step: { text: 'run exit 28', target: 'dev-vnc', at: '2026-11-29T10:00:00Z', unanswered: false } });
  assert.equal(t(endKey(wrong) ?? 'agent.state.done', { target: 'dev-vnc' }), 'The agent’s run on dev-vnc ended unfinished: its last change failed.');
  assert.equal(t(stateKey(wrong)), 'It ended, but its last change failed.');
});

test("ux-agent-session-ends: a run over several targets is named by the watched session's target, not its first", () => {
  const first = { target: 'dev-ssh', kind: 'terminal' as const, handle: 'sh-1', recording: 's-1' };
  const second = { target: 'dev-vnc', kind: 'desktop' as const, handle: 'sh-2', recording: 's-2' };
  const both = run({ target: 'dev-ssh', targets: ['dev-ssh', 'dev-vnc'], session: 'sh-1', sessions: [first, second] });
  assert.equal(targetOfSession(both, 'sh-2'), 'dev-vnc');
  assert.equal(targetOfSession(both, 'sh-1'), 'dev-ssh');
  // A session its sessions don't list (its first, named only by `session`) is on the run's target.
  assert.equal(targetOfSession(run({ target: 'dev-vnc', session: 'sh-3', sessions: [] }), 'sh-3'), 'dev-vnc');
});

test("a server's reason is said as a sentence", () => {
  assert.equal(sentence('you have 16 runs going, the most at once: stop one, or wait for one to end'), 'You have 16 runs going, the most at once: stop one, or wait for one to end.');
  assert.equal(sentence('  already a sentence.  '), 'Already a sentence.');
  assert.equal(sentence('Why?'), 'Why?');
  assert.equal(sentence(''), '');
});

test("agent-run-conversation: an asking run's state says it waits for the reply, and hasn't ended", () => {
  assert.equal(t(stateKey(run({ state: 'asking' }))), 'It waits for your reply.');
  assert.equal(ended(run({ state: 'asking' })), false);
});

test("agent-run-provider-trouble: a retrying run says its provider can't answer, and hasn't ended", () => {
  const held = run({ state: 'retrying' });
  assert.equal(t(stateKey(held), stateParams(held)), 'Its provider can’t answer just now: Salsa asks it again, and the agent goes on once it answers.');
  assert.equal(ended(held), false);
});

test('agent-tasks-long: a sleeping run says what it waits for and until when', () => {
  // The status: what it waits for, the model's words, and until when.
  const asleep = run({ state: 'sleeping', wait: { what: 'the file', check_every: 60, until: '2026-11-30T10:00:00Z', next_check: '2026-11-30T09:01:00Z', checks: 3, turn_waited_s: null, region: null, last_check: null, failed_checks: 0, last_failure: null, failing_since: null } });
  assert.equal(stateKey(asleep), 'agent.state.sleeping');
  const said = t(stateKey(asleep), stateParams(asleep));
  assert.match(said, /^It waits for the file, until .+2026.+\. Salsa checks for it and wakes the agent when it comes\.$/);
  assert.ok(!ended(asleep));
});

test("a run over several targets: each target's tab follows it, and lists its other sessions (agent-run-several-targets)", () => {
  const both = run({ target: 'dev-ssh', kind: 'terminal', targets: ['dev-ssh', 'dev-vnc'] });
  assert.equal(runFor([both], 'dev-vnc'), both);
  assert.equal(runFor([both], 'dev-ssh'), both);
  assert.equal(runFor([both], 'other'), null);
  const events = [
    event(0, 'session', '', { handle: 'sh-ssh', desktop: false, target: 'dev-ssh', recording: 's-1' }),
    event(1, 'session', '', { handle: 'sh-vnc', desktop: true, target: 'dev-vnc', recording: 's-2' }),
    event(2, 'lease', 'On dev-vnc: A person took over: the agent waits for the hand-back.', { state: 'person', request: null, handle: 'sh-vnc', target: 'dev-vnc' }),
    event(3, 'lease', 'On dev-ssh: Paused: the agent asks for a person.', { state: 'paused', request: { kind: 'other', reason: 'Type it' }, handle: 'sh-ssh', target: 'dev-ssh' }),
  ];
  // What a person watches on a target, as @salsa/elements' `agentWatch` says it (its own tests hold
  // it on these events; the package defines its elements as it loads, which node can't): here, a
  // desktop's session.
  const agentWatch = (all: readonly RunEvent[], target: string) => {
    const handle = all.find((e) => e.kind === 'session' && e.detail.target === target && e.detail.desktop === true)?.detail.handle;
    return typeof handle === 'string' ? { id: handle, kind: 'desktop' as const, session: handle } : null;
  };
  // The dev-ssh panel's others: dev-vnc, watched while the run goes on.
  assert.deepEqual(othersOf(both, events, 'dev-ssh', agentWatch), [{ target: 'dev-vnc', watch: { id: 'sh-vnc', kind: 'desktop', session: 'sh-vnc' } }]);
  assert.deepEqual(othersOf({ ...both, state: 'done' }, events, 'dev-ssh', agentWatch), [{ target: 'dev-vnc', watch: null }]);
});

test('a task or a message over the limit is refused in words that name it, counted as the server counts', () => {
  assert.equal(tooLong('a'.repeat(MAX_TEXT)), null);
  // Trimmed first, as the server trims.
  assert.equal(tooLong(`  ${'a'.repeat(MAX_TEXT)}\n`), null);
  // A character outside the BMP is one, not two UTF-16 units.
  assert.equal(tooLong('😀'.repeat(MAX_TEXT)), null);
  const long = tooLong('a'.repeat(20_000));
  assert.deepEqual(long, { chars: '20,000', max: '4,000' });
  assert.equal(t('agent.text.long', long ?? {}), 'This has 20,000 characters: the agent takes at most 4,000. Shorten it.');
  assert.deepEqual(tooLong('😀'.repeat(MAX_TEXT + 1)), { chars: '4,001', max: '4,000' });
});

test("follow-up-home: a run's controls name it by its task's first words, so two runs on one target differ", () => {
  assert.equal(taskWords('Type salsa in the window'), 'Type salsa in the window');
  assert.equal(taskWords('  Check   the\ndisk  '), 'Check the disk');
  assert.equal(taskWords('Renew the licence, then restart the server and say what it printed'), 'Renew the licence, then restart the…');
  assert.equal(taskWords('Look, then say.'), 'Look, then say.');
  // A word with no space in it is cut by its characters, as code points.
  assert.equal(taskWords('x'.repeat(4000)), `${'x'.repeat(40)}…`);
  assert.equal(taskWords('😀'.repeat(41)), `${'😀'.repeat(40)}…`);
  assert.equal(t('runs.stop.label', runWords(run({ task: 'Check the disk on the build host please now' }))), 'Stop the run “Check the disk on the build…” on fake');
  assert.equal(t('runs.watch.label', runWords(run(), 'dev-vnc')), 'Watch the run “Type salsa” on dev-vnc');
});
