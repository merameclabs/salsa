// A run's row at a glance: its pill, its time, its targets' kinds, and where the
// rows stand while the person is on the lists.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Run } from '@salsa/api';

import { t } from '../messages/index.ts';
import { arrange, arrived, layoutOf, pillOf, spanText, targetsOf, timeOf, turnOf } from './glance.ts';
import { type Row, lists } from './model.ts';

const run = (id: string, more: Partial<Run> = {}): Run => ({
  id,
  task: 'Type salsa in the window',
  target: `desk-${id}`,
  kind: 'desktop',
  provider: 'claude',
  model: 'claude-opus-5-5',
  state: 'running',
  session: null,
  sessions: [],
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

const row = (r: Run, need: Row['need'] = null): Row => ({ run: r, need, session: null, open: [] });

const NOW = Date.parse('2026-11-29T10:12:30Z');

test('a span of time is said to its two largest units', () => {
  assert.equal(spanText(-5), '0 s');
  assert.equal(spanText(999), '0 s');
  assert.equal(spanText(12_400), '12 s');
  assert.equal(spanText(3 * 60_000 + 59_000), '3 min');
  assert.equal(spanText(60 * 60_000), '1 h');
  assert.equal(spanText(65 * 60_000), '1 h 5 min');
  assert.equal(spanText(24 * 3_600_000), '1 d');
  assert.equal(spanText(51 * 3_600_000), '2 d 3 h');
});

test("a run's pill: what needs the person first, then its state's word and tone", () => {
  const waits = run('a', { state: 'waiting', waiting: 'ap-1' });
  assert.deepEqual(pillOf(row(waits, { kind: 'confirm', approval: 'ap-1' })), { tone: 'warning', key: 'runs.pill.needs' });
  assert.equal(t(pillOf(row(waits, { kind: 'confirm', approval: 'ap-1' })).key), 'Needs you');
  // Paused or held by the person is a need too, whatever the run's own state.
  assert.equal(pillOf(row(run('b'), { kind: 'paused' })).tone, 'warning');
  const tones = (['starting', 'running', 'sleeping', 'retrying', 'done', 'failed', 'stopped', 'budget', 'killed'] as const).map((state) => {
    const p = pillOf(row(run('c', { state })));
    return [state, p.tone, t(p.key)];
  });
  assert.deepEqual(tones, [
    ['starting', 'info', 'Starting'],
    ['running', 'info', 'Working'],
    ['sleeping', 'neutral', 'Waiting'],
    ['retrying', 'neutral', 'Retrying'],
    ['done', 'success', 'Done'],
    ['failed', 'danger', 'Failed'],
    ['stopped', 'neutral', 'Stopped'],
    ['budget', 'danger', 'Over budget'],
    ['killed', 'danger', 'Killed'],
  ]);
});

test('how long a run waited for the person, waited for a change, has run, or ran', () => {
  const said = (r: Row) => {
    const time = timeOf(r, NOW);
    return [t(time.key, time.params), time.from];
  };
  // A confirmation, a reply and a request count from the run's `since` (which outlives a restart
  // of the server); a request with none from its own time.
  const waits = run('a', { state: 'waiting', waiting: 'ap-1', since: '2026-11-29T10:10:00Z' });
  assert.deepEqual(said(row(waits, { kind: 'confirm', approval: 'ap-1' })), ['Waiting 2 min for you', '2026-11-29T10:10:00Z']);
  assert.deepEqual(said(row(run('b', { state: 'asking', since: '2026-11-29T10:12:00Z' }), { kind: 'reply' })), ['Waiting 30 s for you', '2026-11-29T10:12:00Z']);
  const asked = { kind: 'request', request: { kind: 'captcha', reason: 'r', created: '2026-11-29T10:02:30Z' } } as const;
  assert.deepEqual(said(row(run('c'), asked)), ['Waiting 10 min for you', '2026-11-29T10:02:30Z']);
  assert.deepEqual(said(row(run('c', { since: '2026-11-29T09:02:30Z' }), asked)), ['Waiting 1 h 10 min for you', '2026-11-29T09:02:30Z']);
  // Paused or held, Salsa doesn't know since when: how long it has run.
  assert.deepEqual(said(row(run('d'), { kind: 'paused' })), ['Running 12 min', '2026-11-29T10:00:00Z']);
  // A confirmation with no `since` (a server before it) says how long it has run too.
  assert.deepEqual(said(row(run('e', { state: 'waiting', waiting: 'ap-2' }), { kind: 'confirm', approval: 'ap-2' })), ['Running 12 min', '2026-11-29T10:00:00Z']);
  assert.deepEqual(said(row(run('f', { state: 'sleeping', since: '2026-11-29T09:12:30Z' }))), ['Waiting 1 h for a change', '2026-11-29T09:12:30Z']);
  // Held up by its provider, since its trouble began.
  assert.deepEqual(said(row(run('h', { state: 'retrying', since: '2026-11-29T10:11:00Z' }))), ['Waiting 1 min for its provider', '2026-11-29T10:11:00Z']);
  assert.deepEqual(said(row(run('g', { state: 'done', ended_at: '2026-11-29T10:01:05Z' }))), ['Ran 1 min', '2026-11-29T10:00:00Z']);
});

test("a-waiting-run-s-check-costs-the-store: a sleeping run's card says when its last check waited its turn", () => {
  const wait = { what: 'the file', check_every: 2, until: '2026-11-29T11:00:00Z', next_check: '2026-11-29T10:12:02Z', checks: 40 };
  const said = (r: Run) => {
    const turn = turnOf(r);
    return turn === null ? null : t(turn.key, turn.params);
  };
  assert.equal(said(run('a', { state: 'sleeping', wait: { ...wait, turn_waited_s: null } })), null);
  assert.equal(said(run('b', { state: 'sleeping', wait: { ...wait, turn_waited_s: 3 } })), 'Its last check waited 3 s for its turn: many runs wait, and Salsa checks only so many a second.');
  assert.equal(said(run('c', { state: 'sleeping', wait: { ...wait, turn_waited_s: 90 } })), 'Its last check waited 1 min for its turn: many runs wait, and Salsa checks only so many a second.');
  // A run that doesn't sleep says nothing of its checks.
  assert.equal(said(run('d', { state: 'running', wait: { ...wait, turn_waited_s: 3 } })), null);
});

test("a run's targets, each with its kind once Salsa knows it", () => {
  const several = run('a', {
    kind: 'terminal',
    targets: ['ssh-1', 'vnc-1', 'rdp-1'],
    target: 'ssh-1',
    sessions: [{ target: 'vnc-1', kind: 'desktop', handle: 'sh-v', recording: 's-v' }],
  });
  assert.deepEqual(targetsOf(several), [
    { name: 'ssh-1', kind: 'terminal' },
    { name: 'vnc-1', kind: 'desktop' },
    { name: 'rdp-1', kind: null },
  ]);
});

test('while the person is on the lists, no row moves and a new run waits; once off, each goes to its list', () => {
  const a = run('a');
  const b = run('b');
  const before = lists([b, a], []);
  const was = arrange(null, before, true);
  assert.deepEqual(was, { needs: [], running: ['b', 'a'], ended: [] });
  // b ends and c starts, while the person is on the lists: b stays in its place, c waits.
  const c = run('c');
  const after = lists([c, { ...b, state: 'done', ended_at: '2026-11-29T10:05:00Z' }, a], []);
  const held = arrange(was, after, true);
  assert.deepEqual(held, { needs: [], running: ['b', 'a'], ended: [] });
  assert.deepEqual(arrived(was, held), []);
  // Off them: b to the ended, c at the top of its list, and announced.
  const off = arrange(held, after, false);
  assert.deepEqual(off, layoutOf(after));
  assert.deepEqual(off, { needs: [], running: ['c', 'a'], ended: ['b'] });
  assert.deepEqual(arrived(held, off), ['c']);
  // A run no longer read leaves, even held; the first layout announces nothing.
  assert.deepEqual(arrange(off, lists([c, a], []), true), { needs: [], running: ['c', 'a'], ended: [] });
  assert.deepEqual(arrived(null, off), []);
});
