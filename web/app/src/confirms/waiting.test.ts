// The poller of what waits asks once for a page that has just shown while a read is on its way
// (`refreshIfIdle`), and again after an act (`refresh`). Between them a wait
// for the next change is always on its way while the page is visible:
// a wait that answers nothing changed waits again with
// the same version, and a hidden page asks nothing more. Each read but the first asks what changed
// from the version it has, and an answer it can't read without what it hasn't is followed by a
// read of every list.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Run } from '@salsa/api';

const asked: string[] = [];
const answers: ((body: object) => void)[] = [];
const page = { visibilityState: 'visible', addEventListener() {}, removeEventListener() {} };

globalThis.fetch = ((input: string | URL | Request) => {
  asked.push(String(input));
  return new Promise<Response>((resolve) => {
    answers.push((body) => resolve(new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })));
  });
}) as typeof fetch;
Object.assign(globalThis, { document: page });

const { agentOf, decided, merged, refresh, refreshIfIdle, runOf, start, stop, waiting } = await import('./waiting.ts');

const lists = (version: string) => ({ version, approvals: [], sessions: [], runs: [] });
const unchanged = (version: string) => ({ version, approvals: null, sessions: null, runs: null });

/** The reads sent once those asked have gone out: `now` (every list, at once), the version waited
 * from, or `VERSION now` (what changed from it, at once). */
async function reads(): Promise<string[]> {
  await new Promise((r) => setTimeout(r, 0));
  return asked.map((url) => {
    assert.ok(url.startsWith('/api/v1/me/waiting'), url);
    const query = new URL(url, 'https://x').searchParams;
    const after = query.get('after');
    if (after === null) return 'now';
    return query.has('wait_ms') ? after : `${after} now`;
  });
}

/** Answers the newest read with `body`, and lets its promise settle. */
async function answer(body: object): Promise<void> {
  answers.splice(0, answers.length - 1);
  answers.pop()?.(body);
  for (let i = 0; i < 20; i += 1) await new Promise((r) => setTimeout(r, 0));
}

test('one read, then a wait for the next change always on its way', async () => {
  start();
  assert.deepEqual(await reads(), ['now']);
  refreshIfIdle();
  assert.deepEqual(await reads(), ['now'], 'the read on its way answers it');

  await answer(lists('v1'));
  assert.equal(waiting().state, 'ready');
  assert.deepEqual(await reads(), ['now', 'v1'], 'a wait from v1 follows');
  refreshIfIdle();
  assert.deepEqual(await reads(), ['now', 'v1'], 'the wait on its way answers any change');

  await answer(unchanged('v1'));
  assert.deepEqual(await reads(), ['now', 'v1', 'v1'], 'nothing changed: the same wait again');
  await answer(lists('v2'));
  assert.deepEqual(await reads(), ['now', 'v1', 'v1', 'v2']);

  refresh();
  assert.deepEqual((await reads()).at(-1), 'v2 now', 'after an act, a read at once of what changed replaces the wait');
  await answer(lists('v3'));
  assert.deepEqual((await reads()).at(-1), 'v3');

  // A hidden page asks nothing more once its wait answers.
  page.visibilityState = 'hidden';
  const before = (await reads()).length;
  await answer(lists('v4'));
  assert.equal((await reads()).length, before);
  page.visibilityState = 'visible';
  stop();

  asked.splice(0);
  start();
  assert.deepEqual(await reads(), ['now'], 'a stop forgets the version and the read on its way');
  stop();
  answers.splice(0);
});

/** A run of the answers' own, `id` in `state`. */
const run = (id: string, state = 'done') => ({ id, state }) as unknown as Run;
const ids = (runs: readonly Run[]) => runs.map((r) => `${r.id}:${r.state}`);

test('an answer to a version carries what changed, and the page has the rest', () => {
  const had = { approvals: [], sessions: [], runs: [run('r3', 'running'), run('r2'), run('r1')], endedCursor: 'c1' };
  // One run changed: the others are the page's, in the answer's order.
  const one = merged(had, { version: 'v2', approvals: null, sessions: null, runs: [run('r3')], run_ids: ['r3', 'r2', 'r1'], ended_cursor: 'c1' });
  assert.deepEqual(ids(one?.runs ?? []), ['r3:done', 'r2:done', 'r1:done']);
  assert.equal(one?.approvals, had.approvals, 'an unchanged list is the one the page has');
  // A new run first, and the oldest no longer among them; the cursor moves on.
  const pushed = merged(had, { version: 'v3', approvals: null, sessions: null, runs: [run('r4', 'starting')], run_ids: ['r4', 'r3', 'r2'], ended_cursor: 'c2' });
  assert.deepEqual(ids(pushed?.runs ?? []), ['r4:starting', 'r3:running', 'r2:done']);
  assert.equal(pushed?.endedCursor, 'c2');
  // Every run (no ids): as given.
  assert.deepEqual(ids(merged(had, { version: 'v4', approvals: [], sessions: [], runs: [run('r9')], run_ids: null, ended_cursor: null })?.runs ?? []), ['r9:done']);
  // The runs unchanged: the page's, with its cursor.
  assert.equal(merged(had, { version: 'v1', approvals: null, sessions: null, runs: null, run_ids: null, ended_cursor: null })?.endedCursor, 'c1');
  // What the page hasn't: no lists, or a run named that neither has.
  assert.equal(merged(null, { version: 'v1', approvals: null, sessions: [], runs: [], run_ids: null, ended_cursor: null }), null);
  assert.equal(merged(had, { version: 'v5', approvals: null, sessions: null, runs: [], run_ids: ['r3', 'r0'], ended_cursor: null }), null);
});

test("an answer that names a run the page hasn't is followed by a read of every list", async () => {
  asked.splice(0);
  start();
  await answer({ version: 'v1', approvals: [], sessions: [], runs: [run('r1')], run_ids: null, ended_cursor: null });
  assert.deepEqual(await reads(), ['now', 'v1']);
  await answer({ version: 'v2', approvals: null, sessions: null, runs: [], run_ids: ['r0', 'r1'], ended_cursor: null });
  assert.deepEqual(await reads(), ['now', 'v1', 'now'], 'r0 is no run of the page\'s');
  await answer({ version: 'v2', approvals: [], sessions: [], runs: [run('r0'), run('r1')], run_ids: null, ended_cursor: null });
  const w = waiting();
  assert.ok(w.state === 'ready');
  assert.deepEqual(ids(w.runs), ['r0:done', 'r1:done']);
  assert.deepEqual(await reads(), ['now', 'v1', 'now', 'v2']);
  stop();
  answers.splice(0);
});

test('a read at once shows the lists as they are, even when nothing changed', async () => {
  asked.splice(0);
  start();
  const pending = { id: 'ap1' };
  await answer({ version: 'v1', approvals: [pending], sessions: [], runs: [], run_ids: null, ended_cursor: null });
  // A decision that failed hides the confirmation at once, and the read after it finds it as it was.
  decided('ap1');
  const w = waiting();
  assert.ok(w.state === 'ready' && w.items.length === 0);
  assert.deepEqual((await reads()).at(-1), 'v1 now');
  await answer(unchanged('v1'));
  const after = waiting();
  assert.ok(after.state === 'ready');
  assert.deepEqual(after.items, [pending], 'the confirmation still pending is shown again');
  stop();
  answers.splice(0);
});

// A run that slept and woke works in a session newer than those it lists: its session is still
// named by its task, found by its agent's id (`RUN/for:USER`), not `Agent run ru-…`.
test("a run's session it doesn't list is still named by the run's task", () => {
  const woke = { id: 'ru-0123456789abcdef01234567', task: 'Wait for the backup', session: null, sessions: [{ handle: 'sh-old', target: 'dev-ssh' }] } as unknown as Run;
  const open = { handle: 'sh-new', agent: `${woke.id}/for:u-1`, agent_name: `Agent run ${woke.id}`, target: 'dev-ssh' } as unknown as Parameters<typeof agentOf>[0];
  assert.equal(runOf(open, [woke]), woke);
  assert.equal(agentOf(open, [woke]), 'Wait for the backup');
  assert.equal(agentOf({ ...open, agent: 'ct-1/for:u-1', agent_name: 'nightly' }, [woke]), 'nightly');
});
