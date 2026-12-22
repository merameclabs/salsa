// The runs view's model: which runs need the person and why, the three lists in
// their order, and what the banner and the title count.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { AgentSession, Approval, Run } from '@salsa/api';

import { t } from '../messages/index.ts';
import { agentOf, appTitle, inboxCount, ownJoined, pendingCount, runsWords, sessionSays, waitingCount, waitingWords } from '../confirms/waiting.ts';
import { arrived, blockedCount, endedWords, keptSummary, lists, needKey, needOf, needingCount, neededKey, needsOf, openOf, replies, type Row, sessionOf, sleeping, unfinishedOf, waitedFrom } from './model.ts';
import { sessionsOf, watchOf } from './sessions.ts';

const run = (id: string, more: Partial<Run> = {}): Run => ({
  id,
  task: 'Type salsa in the window',
  target: `desk-${id}`,
  kind: 'desktop',
  provider: 'claude',
  model: 'claude-opus-5-5',
  state: 'running',
  session: `sh-${id}`,
  sessions: [{ target: `desk-${id}`, kind: 'desktop', handle: `sh-${id}`, recording: `s-${id}` }],
  waiting: null,
  wait: null,
  tokens: 0,
  budget: 1000,
  skill: null,
  created_at: '2026-11-29T10:00:00Z',
  ended_at: null,
  since: null,
  step: null,
  answer: null,
  summary: null,
  ended_reason: null,
  ...more,
  targets: more.targets ?? [more.target ?? `desk-${id}`],
});

const session = (handle: string, more: Partial<AgentSession> = {}): AgentSession => ({
  handle,
  agent: 'ru-1/for:dev',
  agent_name: 'run',
  target: 'desk',
  kind: 'vnc',
  created: '2026-11-29T10:00:01Z',
  lease: { state: 'agent', epoch: 0 },
  watch: handle,
  jobs: [],
  request: null,
  suspended: false,
  suspended_reason: null,
  ...more,
});

const request = { id: 'rq-1', kind: 'captcha', reason: 'Solve the <b>CAPTCHA</b>', state: 'pending', created: '2026-11-29T10:00:02Z', expires_at: null } as const;

test('a run needs the person for a confirmation, a request, a pause or their hold, in that order, and only while it goes on', () => {
  const waits = run('a', { state: 'waiting', waiting: 'ap-1' });
  assert.deepEqual(needOf(waits, []), { kind: 'confirm', approval: 'ap-1' });
  // A confirmation comes first, whatever its session says.
  assert.deepEqual(needOf(waits, [session('sh-a', { lease: { state: 'paused', epoch: 1 }, request })]), { kind: 'confirm', approval: 'ap-1' });
  const going = run('b');
  assert.equal(needOf(going, []), null);
  assert.equal(needOf(going, [session('sh-b')]), null);
  assert.deepEqual(needOf(going, [session('sh-b', { lease: { state: 'paused', epoch: 1 }, request })]), {
    kind: 'request',
    request: { kind: 'captcha', reason: 'Solve the <b>CAPTCHA</b>', created: '2026-11-29T10:00:02Z' },
  });
  // A request a person took is no longer waiting: the person holds the session.
  assert.deepEqual(needOf(going, [session('sh-b', { lease: { state: 'person', epoch: 2 }, request: { ...request, state: 'taken' } })]), { kind: 'person', on: 'desktop' });
  assert.deepEqual(needOf(going, [session('sh-b', { lease: { state: 'paused', epoch: 1 } })]), { kind: 'paused' });
  assert.deepEqual(needOf(going, [session('sh-b', { lease: { state: 'person', epoch: 1 } })]), { kind: 'person', on: 'desktop' });
  // An ended run needs no one: over its budget too, since the server ends it there.
  for (const state of ['done', 'failed', 'stopped', 'budget', 'killed'] as const) {
    assert.equal(needOf(run('c', { state, ended_at: '2026-11-29T10:05:00Z' }), [session('sh-c', { lease: { state: 'paused', epoch: 1 } })]), null, state);
  }
  assert.equal(needKey({ kind: 'confirm', approval: 'ap-1' }), 'runs.need.confirm');
  assert.equal(needKey({ kind: 'paused' }), 'runs.need.paused');
  assert.equal(t(needKey({ kind: 'person' })), 'You have its desktop: it waits for you to hand it back.');
});

test('three runs at once: the one that waits for the person is listed first, then those at work, then the ended', () => {
  const working = run('a');
  const waits = run('b', { state: 'waiting', waiting: 'ap-2' });
  const done = run('c', { state: 'done', ended_at: '2026-11-29T10:05:00Z' });
  const paused = run('d');
  const sessions = [session('sh-a'), session('sh-d', { lease: { state: 'paused', epoch: 1 } }), session('sh-c', { lease: { state: 'person', epoch: 1 } })];
  // The server's order, newest first, is kept within each list.
  const shown = lists([paused, done, waits, working], sessions);
  assert.deepEqual(
    shown.needs.map((r) => r.run.id),
    ['d', 'b'],
  );
  assert.deepEqual(
    shown.running.map((r) => r.run.id),
    ['a'],
  );
  assert.deepEqual(
    shown.ended.map((r) => r.run.id),
    ['c'],
  );
  // An ended run's session isn't its own any more (its handle may name nothing, or a session gone).
  assert.equal(shown.ended[0]?.session, null);
  assert.equal(sessionOf(working, sessions)?.handle, 'sh-a');
  assert.equal(sessionOf(run('e', { session: null }), sessions), null);
  assert.deepEqual(lists([], []), { needs: [], running: [], ended: [] });
});

test('the banner counts the runs that need the person, and the title each thing that waits once', () => {
  const runs = [run('a', { state: 'waiting', waiting: 'ap-1' }), run('b'), run('c'), run('d')];
  const sessions = [session('sh-b', { lease: { state: 'paused', epoch: 1 } }), session('sh-c', { lease: { state: 'paused', epoch: 1 }, request }), session('sh-d')];
  assert.equal(needingCount(runs, sessions), 3);
  // Only the paused one without a request: the confirmation and the request are counted as such.
  assert.equal(blockedCount(runs, sessions), 1);
  const counts = waitingCount({ state: 'ready', items: [], requests: 1, runs, sessions });
  assert.deepEqual(counts, { confirms: 0, requests: 1, replies: 0, blocked: 1, runs: 3 });
  assert.equal(pendingCount({ ...counts, confirms: 1 }), 3);
  assert.equal(appTitle('Runs', { ...counts, confirms: 1 }), '(3) Runs · Salsa');
  assert.equal(appTitle('Runs', { confirms: 0, requests: 0, replies: 0, blocked: 1, runs: 1 }), '(1) Runs · Salsa');
  assert.equal(runsWords({ runs: 0 }), '');
  assert.equal(runsWords({ runs: 1 }), '1 run needs you');
  assert.equal(runsWords({ runs: 3 }), '3 runs need you');
});

test("a desktop's run is watched by its session while it goes on; a terminal's isn't", () => {
  assert.deepEqual(watchOf(run('a')), { id: 'sh-a', kind: 'desktop' });
  assert.equal(watchOf(run('a', { session: null })), null);
  assert.equal(watchOf(run('a', { kind: 'terminal' })), null);
  assert.equal(watchOf(run('a', { kind: 'terminal' }), session('sh-a', { kind: 'ssh', watch: null })), null);
  assert.equal(watchOf(run('a', { state: 'stopped', ended_at: '2026-11-29T10:05:00Z' })), null);
});

test('agent-run-conversation: a run whose agent asked something needs the reply, after a confirmation and before a pause; the Inbox counts it', () => {
  const asks = run('a', { state: 'asking' });
  assert.deepEqual(needOf(asks, []), { kind: 'reply' });
  assert.deepEqual(needOf(asks, [session('sh-a', { lease: { state: 'paused', epoch: 1 } })]), { kind: 'reply' });
  assert.equal(t(needKey({ kind: 'reply' })), 'It answered, and waits for you: reply, or mark the task done.');
  const runs = [asks, run('b'), run('c', { state: 'done', ended_at: '2026-11-29T10:05:00Z' })];
  assert.deepEqual(
    lists(runs, []).needs.map((r) => r.run.id),
    ['a'],
  );
  assert.deepEqual(
    replies(runs).map((r) => r.id),
    ['a'],
  );
  const counts = waitingCount({ state: 'ready', items: [], requests: 0, runs, sessions: [] });
  assert.deepEqual(counts, { confirms: 0, requests: 0, replies: 1, blocked: 0, runs: 1 });
  // Counted once: by the Inbox and the title, as a reply, and by Runs.
  assert.equal(inboxCount(counts), 1);
  assert.equal(pendingCount(counts), 1);
  assert.equal(appTitle('Runs', counts), '(1) Runs · Salsa');
  assert.equal(waitingWords(counts), '1 agent waits for your reply');
  assert.equal(waitingWords({ confirms: 1, requests: 0, replies: 2 }), '1 confirmation waits for you, 2 agents wait for your reply');
});

test("a terminal's run is watched by the terminal its runner opened for the person, the newest first (agent-runs-terminal-ask)", () => {
  const job = (n: number) => ({ job: `j-${n}`, command: 'exec "${SHELL:-/bin/sh}" -l', cols: 100, rows: 30, created: '2026-11-29T10:00:03Z', watch: `sh-t/j-${n}` });
  const terminal = run('t', { kind: 'terminal' });
  const ssh = session('sh-t', { kind: 'ssh', watch: null, jobs: [job(2), job(1)] });
  assert.deepEqual(watchOf(terminal, ssh), { id: 'sh-t/j-2', kind: 'terminal' });
  // Another run's session isn't this one's; an ended run is watched no more.
  assert.equal(watchOf(run('u', { kind: 'terminal' }), ssh), null);
  assert.equal(watchOf(run('t', { kind: 'terminal', state: 'done', ended_at: '2026-11-29T10:05:00Z' }), ssh), null);
  // Its person holds the terminal, said as a terminal's.
  assert.equal(t(needKey({ kind: 'person' }, 'terminal')), 'You have its terminal: it waits for you to hand it back.');
  assert.equal(needKey({ kind: 'paused' }, 'terminal'), 'runs.need.paused');
});

test('agent-tasks-long: a sleeping run needs no one and is at work; the Inbox lists it among those waiting for a change', () => {
  const wait = { what: 'the file', check_every: 60, until: '2026-11-30T10:00:00Z', next_check: '2026-11-30T09:01:00Z', checks: 1, turn_waited_s: null };
  const asleep = run('a', { state: 'sleeping', wait, session: null });
  const going = run('b');
  assert.equal(needOf(asleep, []), null);
  const shown = lists([asleep, going], []);
  assert.deepEqual(
    shown.running.map((r) => r.run.id),
    ['a', 'b'],
  );
  assert.equal(watchOf(asleep), null, 'nothing to watch while it waits');
  assert.deepEqual(
    sleeping([asleep, going]).map((r) => r.id),
    ['a'],
  );
  assert.equal(needingCount([asleep], []), 0);
  assert.equal(inboxCount({ confirms: 0, requests: 0, replies: replies([asleep]).length }), 0);
});

test('a run over several targets lists each session, with its watch and its recording, and needs the person for any of them (agent-run-several-targets)', () => {
  const both = run('m', {
    target: 'dev-ssh',
    kind: 'terminal',
    targets: ['dev-ssh', 'dev-vnc'],
    session: 'sh-ssh',
    sessions: [
      { target: 'dev-ssh', kind: 'terminal', handle: 'sh-ssh', recording: 's-ssh' },
      { target: 'dev-vnc', kind: 'desktop', handle: 'sh-vnc', recording: 's-vnc' },
    ],
  });
  const open = [session('sh-vnc', { target: 'dev-vnc', lease: { state: 'person', epoch: 1 } }), session('sh-other'), session('sh-ssh', { target: 'dev-ssh', kind: 'ssh' })];
  // Its own sessions, of all those open.
  assert.deepEqual(openOf(both, open).map((s) => s.handle), ['sh-vnc', 'sh-ssh']);
  // The person holds its desktop: it needs them, though its first session doesn't.
  assert.deepEqual(needOf(both, openOf(both, open)), { kind: 'person', on: 'desktop' });
  // Said as the desktop it is, though the run's first target is a terminal.
  assert.equal(t(needKey({ kind: 'person', on: 'desktop' }, 'terminal')), 'You have its desktop: it waits for you to hand it back.');
  assert.deepEqual(lists([both], open).needs[0]?.open.length, 2);
  // The desktop is watched; the terminal has nothing to watch until its runner opens one.
  assert.deepEqual(sessionsOf(both, openOf(both, open)), [
    { target: 'dev-ssh', watch: null, recording: 's-ssh' },
    { target: 'dev-vnc', watch: { id: 'sh-vnc', kind: 'desktop' }, recording: 's-vnc' },
  ]);
  // Ended: nothing to watch, both recordings still linked.
  const done = { ...both, state: 'done' as const, ended_at: '2026-11-29T10:05:00Z' };
  assert.deepEqual(
    sessionsOf(done, openOf(done, open)).map((s) => [s.watch, s.recording]),
    [
      [null, 's-ssh'],
      [null, 's-vnc'],
    ],
  );
});

test("home's Needs you: the confirmations first, each with its run's task, then the runs that need the person otherwise, each once", () => {
  const approval = (id: string) => ({ id, target: 'desk' }) as unknown as Approval;
  const held = run('a', { state: 'waiting', waiting: 'ap-1', task: 'Click OK', since: '2026-11-29T09:00:00Z' });
  // Its confirmation not read yet: the run is listed, with its Answer.
  const unread = run('b', { state: 'waiting', waiting: 'ap-9' });
  const asking = run('c', { state: 'asking' });
  const going = run('d');
  const done = run('e', { state: 'done', ended_at: '2026-11-29T10:05:00Z' });
  const needs = needsOf({ items: [approval('ap-2'), approval('ap-1')], runs: [held, unread, asking, going, done], sessions: [] });
  assert.deepEqual(
    needs.map((n) => (n.kind === 'confirm' ? `${n.approval.id}:${n.task}:${n.since}` : n.row.run.id)),
    ['ap-2:null:null', 'ap-1:Click OK:2026-11-29T09:00:00Z', 'b', 'c'],
  );
  assert.deepEqual(needsOf({ items: [], runs: [going, done], sessions: [] }), []);
});

test('since when a run has waited for the person: its `since` (which outlives a restart), else a request\'s own time', () => {
  const row = (r: Run): Row => ({ run: r, need: needOf(r, []), session: null, open: [] });
  // A reply and a confirmation: the run's `since`, the one time the Runs card, Needs you and the Inbox say.
  assert.equal(waitedFrom(row(run('a', { state: 'asking', since: '2026-11-29T00:11:00Z' }))), '2026-11-29T00:11:00Z');
  assert.equal(waitedFrom(row(run('b', { state: 'waiting', waiting: 'ap-1', since: '2026-11-29T00:12:00Z' }))), '2026-11-29T00:12:00Z');
  // A request: the run's `since`, else the request's `created`.
  const request = { kind: 'login', reason: 'r', created: '2026-11-29T05:39:00Z' };
  const asks = (since: string | null): Row => ({ run: run('c', { since }), need: { kind: 'request', request }, session: null, open: [] });
  assert.equal(waitedFrom(asks('2026-11-29T00:13:00Z')), '2026-11-29T00:13:00Z');
  assert.equal(waitedFrom(asks(null)), '2026-11-29T05:39:00Z');
  // Paused, or at work: Salsa doesn't say since when.
  assert.equal(waitedFrom({ ...row(run('d')), need: { kind: 'paused' } }), null);
  assert.equal(waitedFrom(row(run('e'))), null);
});

test("home's Needs you: what arrived since an answer was given, by what names each item", () => {
  const approval = (id: string) => ({ id, target: 'desk' }) as unknown as Approval;
  const asking = run('c', { state: 'asking' });
  const read = (items: string[], runs: Run[]) => needsOf({ items: items.map(approval), runs, sessions: [] });
  const before = new Set(read(['ap-1', 'ap-2'], [asking]).map(neededKey));
  assert.deepEqual([...before], ['confirm:ap-1', 'confirm:ap-2', 'run:c']);
  // One answered and gone, another run done: nothing new.
  assert.equal(arrived(before, read(['ap-2'], [])), false);
  assert.equal(arrived(before, []), false);
  // The run held by ap-1, read before the confirmations caught up with its answer: not new.
  assert.equal(arrived(before, read([], [run('a', { state: 'waiting', waiting: 'ap-1' })])), false);
  // A confirmation that came since, or a run that needs the person since.
  assert.equal(arrived(before, read(['ap-2', 'ap-3'], [asking])), true);
  assert.equal(arrived(before, read(['ap-2'], [run('d', { state: 'asking' })])), true);
});

test("a joined session of the person's own agent is named by its target and its run's task (ux-review)", () => {
  const desk = session('sh-a', { target: 'dev-vnc', watch: 'sh-a', agent_name: 'Agent run ru-a' });
  const term = session('sh-b', { target: 'dev-ssh', kind: 'ssh', watch: null, agent_name: 'nightly', jobs: [{ job: 'j-1', command: 'top', cols: 80, rows: 24, created: '2026-11-29T10:00:02Z', watch: 'sh-b/j-1' }] });
  const w = { state: 'ready', items: [], requests: 0, runs: [run('a', { task: 'Renew the licence' })], sessions: [desk, term] } as const;
  assert.deepEqual(ownJoined(w, 'sh-a'), { target: 'dev-vnc', who: 'Renew the licence' });
  // No run of the person's opened it (an app's, a token's): its agent's name.
  assert.deepEqual(ownJoined(w, 'sh-b/j-1'), { target: 'dev-ssh', who: 'nightly' });
  assert.equal(ownJoined(w, 'sh-c'), null);
  assert.equal(ownJoined({ state: 'loading' }, 'sh-a'), null);
  // Its session gone (a tab restored after its run ended): named by the run, on the watched
  // session's own target, not the run's first.
  const both = run('d', {
    task: 'Renew on both',
    state: 'done',
    target: 'dev-ssh',
    targets: ['dev-ssh', 'dev-vnc'],
    session: 'sh-d',
    sessions: [
      { target: 'dev-ssh', kind: 'terminal', handle: 'sh-d', recording: 's-d' },
      { target: 'dev-vnc', kind: 'desktop', handle: 'sh-e', recording: 's-e' },
    ],
  });
  const gone = { ...w, runs: [both], sessions: [] };
  assert.deepEqual(ownJoined(gone, 'sh-e'), { target: 'dev-vnc', who: 'Renew on both' });
  assert.deepEqual(ownJoined(gone, 'sh-d/j-1'), { target: 'dev-ssh', who: 'Renew on both' });
  assert.equal(ownJoined(gone, 'sh-c'), null);
  // The Inbox's table says the same of each session.
  assert.equal(agentOf(desk, w.runs), 'Renew the licence');
  assert.equal(agentOf(desk, []), 'Agent run ru-a');
});

test("the Inbox's sentences of a run's session name the run by its task, quoted, and read rightly (ux-review, verify round 1)", () => {
  const term = session('sh-a', { target: 'dev-ssh', kind: 'ssh', agent_name: 'Agent run ru-a' });
  const runs = [run('a', { task: 'Check the disk', session: 'sh-a' })];
  assert.equal(sessionSays('paused', term, runs), 'Paused the run “Check the disk” on dev-ssh: no one is in control.');
  assert.equal(sessionSays('handed-back', term, runs), 'Handed back: the run “Check the disk” is in control on dev-ssh.');
  assert.equal(sessionSays('pause', term, runs), 'Pause the run “Check the disk” on dev-ssh');
  assert.equal(sessionSays('hand-back', term, runs), 'Hand back to the run “Check the disk” on dev-ssh');
  assert.equal(sessionSays('watch', term, runs), 'Watch the run “Check the disk” on dev-ssh');
  // An app's or a token's session: its agent by name.
  const app = session('sh-b', { target: 'dev-ssh', kind: 'ssh', agent_name: 'nightly' });
  assert.equal(sessionSays('paused', app, runs), 'Paused nightly on dev-ssh: no one is in control.');
  assert.equal(sessionSays('handed-back', app, runs), 'Handed back: nightly is in control on dev-ssh.');
  assert.equal(sessionSays('pause', app, runs), 'Pause nightly on dev-ssh');
  assert.equal(sessionSays('hand-back', app, runs), 'Hand back to nightly on dev-ssh');
  assert.equal(sessionSays('watch', app, runs), 'Watch nightly on dev-ssh');
});

test("a request's need says what the agent asks, not only that it asks", () => {
  const need = { kind: 'request', request: { kind: 'login', reason: 'Sign in, please', created: '2026-11-29T10:00:00Z' } } as const;
  assert.equal(t(needKey(need)), 'The agent asks you to sign in.');
  assert.equal(t(needKey({ ...need, request: { ...need.request, kind: 'unknown' } })), 'The agent asks you for help.');
});

test('a failed run says why, and whose it is to mend: its provider an admin’s; home lists the runs that ended unfinished in the last day', () => {
  const refused = run('p', { state: 'failed', ended_reason: 'provider', provider: 'claude', ended_at: '2026-11-29T10:00:00Z', summary: 'the provider answered 400: out of credit' });
  assert.equal(t(endedWords(refused, false).key, endedWords(refused, false).params), 'It failed: its LLM provider claude refused it, or couldn’t be reached. An admin mends that under Agents, LLM providers.');
  assert.equal(endedWords(refused, true).key, 'runs.why.provider.admin');
  assert.equal(endedWords(run('t', { state: 'failed', ended_reason: 'turns' }), false).key, 'runs.why.turns');
  // A target's refusal and the model giving up, each its own.
  assert.equal(t(endedWords(run('r', { state: 'failed', ended_reason: 'target' }), true).key), 'It failed: a target refused it: its session wouldn’t open. Whoever looks after that target mends that.');
  assert.equal(t(endedWords(run('m', { state: 'failed', ended_reason: 'model' }), false).key), 'It failed: the model gave up on the task. Try again, or put the task another way.');
  // A reason Salsa doesn't know is its state's words, its summary under them.
  assert.equal(endedWords(run('f', { state: 'failed' }), true).key, 'agent.state.failed');
  assert.equal(endedWords(run('b', { state: 'budget', ended_reason: 'provider' }), true).key, 'agent.state.budget');
  const now = Date.parse('2026-11-30T09:00:00Z');
  const runs = [
    refused,
    run('b', { state: 'budget', ended_at: '2026-11-30T08:00:00Z' }),
    run('k', { state: 'killed', ended_at: '2026-11-30T08:30:00Z' }),
    run('old', { state: 'failed', ended_at: '2026-11-29T08:59:59Z' }),
    run('d', { state: 'done', ended_at: '2026-11-30T08:00:00Z' }),
    run('s', { state: 'stopped', ended_at: '2026-11-30T08:00:00Z' }),
    run('g'),
  ];
  assert.deepEqual(
    unfinishedOf(runs, now).map((r) => r.id),
    ['k', 'b', 'p'],
  );
});

test('a row kept in place says a run’s summary after why it ended when the run ended unfinished, and its state alone otherwise', () => {
  const said = 'the provider answered 400: out of credit';
  for (const state of ['failed', 'budget', 'killed'] as const) assert.equal(keptSummary(run(state, { state, summary: said })), said);
  // What ended as the person or the agent meant it to says so, and its summary once it is in Ended.
  for (const state of ['done', 'stopped'] as const) assert.equal(keptSummary(run(state, { state, summary: said })), null);
  // No summary, or one of spaces: the words of why alone, no gap after them.
  assert.equal(keptSummary(run('none', { state: 'failed', summary: null })), null);
  assert.equal(keptSummary(run('blank', { state: 'failed', summary: ' \n' })), null);
});
