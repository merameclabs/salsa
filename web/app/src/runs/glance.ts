// A run's row at a glance, with no DOM: its status pill, how long it has run or
// waited for the person, its targets with their kinds, and where the rows stand while the person
// is on the lists. runs/views.tsx renders it, and runs/glance.test.ts holds it. A module of the
// runs view's chunk: the entry has runs/model.ts alone, for the navigation's count.
//
// - **The pill** says the run's state in a word, its colour repeating it: a run that needs the
//   person `warning`, one at work `info`, done `success`, failed, over its budget or killed
//   `danger`, stopped, waiting for a change or for its provider (`retrying`) `neutral`.
// - **Its time:** how long it has waited for the person, while it does and Salsa knows since when
//   (a confirmation, a reply, a request for a person: `waitedFrom`, the run's `since`, which a
//   restart of the server doesn't reset);
//   how long it has waited for a change, or for its provider; else how long it has run, or ran.
// - **A check that waited its turn**: a sleeping run's
//   card says how long its last check waited, past when it was due, for the instance's checks a
//   second (`turnOf`).
// - **The lists don't move under the person** (`arrange`): while the pointer is on them or the
//   focus is in them, each row stays where it is (its words change in place) and a new run waits;
//   once the person is off them, every run goes to its list, a new one at the top of its own.

import type { Run } from '@salsa/api';

import type { MessageKey, Params } from '../messages/index.ts';
import type { Tone } from '../ds/pill.tsx';
import { ended } from '../workspace/agent-model.ts';
import { type Lists, type Row, waitedFrom } from './model.ts';

/** A run's pill: its tone and its word. */
export function pillOf(row: Row): { readonly tone: Tone; readonly key: MessageKey } {
  if (row.need !== null) return { tone: 'warning', key: 'runs.pill.needs' };
  switch (row.run.state) {
    case 'done':
      return { tone: 'success', key: 'runs.pill.done' };
    case 'failed':
      return { tone: 'danger', key: 'runs.pill.failed' };
    case 'budget':
      return { tone: 'danger', key: 'runs.pill.budget' };
    case 'killed':
      return { tone: 'danger', key: 'runs.pill.killed' };
    case 'stopped':
      return { tone: 'neutral', key: 'runs.pill.stopped' };
    case 'sleeping':
      return { tone: 'neutral', key: 'runs.pill.sleeping' };
    case 'retrying':
      return { tone: 'neutral', key: 'runs.pill.retrying' };
    case 'starting':
      return { tone: 'info', key: 'runs.pill.starting' };
    default:
      return { tone: 'info', key: 'runs.pill.running' };
  }
}

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** A span of time as a person says it, to its two largest units: `12 s`, `3 min`, `1 h 5 min`,
 * `2 d 3 h`. Under a second (or a clock behind the server's) is `0 s`. */
export function spanText(ms: number): string {
  const span = Math.max(0, Math.floor(ms));
  if (span < MINUTE) return `${Math.floor(span / SECOND)} s`;
  if (span < HOUR) return `${Math.floor(span / MINUTE)} min`;
  if (span < DAY) {
    const minutes = Math.floor((span % HOUR) / MINUTE);
    return minutes === 0 ? `${Math.floor(span / HOUR)} h` : `${Math.floor(span / HOUR)} h ${minutes} min`;
  }
  const hours = Math.floor((span % DAY) / HOUR);
  return hours === 0 ? `${Math.floor(span / DAY)} d` : `${Math.floor(span / DAY)} d ${hours} h`;
}

/** Milliseconds since the epoch of `iso`, or null for no such time. */
function at(iso: string | null | undefined): number | null {
  if (iso === null || iso === undefined) return null;
  const ms = Date.parse(iso);
  return Number.isNaN(ms) ? null : ms;
}

/** How long a run has waited for the person, waited for a change, run, or ran, at `now`: the
 * words' key, its params, and the time it counts from (for the `<time>` it is in). */
export function timeOf(row: Row, now: number): { readonly key: MessageKey; readonly params: Params; readonly from: string } {
  const { run } = row;
  const from = waitedFrom(row);
  const waited = at(from);
  if (from !== null && waited !== null) return { key: 'runs.time.waiting', params: { time: spanText(now - waited) }, from };
  const started = at(run.created_at) ?? now;
  if (ended(run)) {
    const end = at(run.ended_at) ?? now;
    return { key: 'runs.time.ran', params: { time: spanText(end - started) }, from: run.created_at };
  }
  const slept = run.state === 'sleeping' || run.state === 'retrying' ? at(run.since) : null;
  if (slept !== null && run.since !== null) return { key: `runs.time.${run.state === 'retrying' ? 'retrying' : 'sleeping'}`, params: { time: spanText(now - slept) }, from: run.since };
  return { key: 'runs.time.running', params: { time: spanText(now - started) }, from: run.created_at };
}

/** What a sleeping run's card says when its last check waited its turn a second or more:
 * the instance checks waiting runs so many a second, and
 * many wait. Null when it didn't wait, or doesn't sleep. */
export function turnOf(run: Run): { readonly key: MessageKey; readonly params: Params } | null {
  const waited = run.state === 'sleeping' ? (run.wait?.turn_waited_s ?? null) : null;
  return waited === null ? null : { key: 'runs.turn', params: { time: spanText(waited * SECOND) } };
}

/** A run's targets in its order, each with its kind: its session's there once one opened, else
 * the run's own kind for its first target; null where Salsa doesn't know it yet. */
export function targetsOf(run: Run): { readonly name: string; readonly kind: Run['kind'] | null }[] {
  return run.targets.map((name, k) => {
    const opened = run.sessions.find((s) => s.target === name);
    return { name, kind: opened?.kind ?? (k === 0 ? run.kind : null) };
  });
}

/** Which runs each list shows, by id, in its order. */
export interface Layout {
  readonly needs: readonly string[];
  readonly running: readonly string[];
  readonly ended: readonly string[];
}

const NAMES = ['needs', 'running', 'ended'] as const;

/** The lists' ids as `lists` has them. */
export function layoutOf(now: Lists): Layout {
  return { needs: now.needs.map((r) => r.run.id), running: now.running.map((r) => r.run.id), ended: now.ended.map((r) => r.run.id) };
}

/** Where the rows stand after a read: as `now` has them, unless the person is on the lists
 * (`hold`), when each run shown stays where it was (one no longer read leaves) and a new one
 * waits, so that nothing moves under the pointer or the focus. */
export function arrange(was: Layout | null, now: Lists, hold: boolean): Layout {
  const live = layoutOf(now);
  if (!hold || was === null) return live;
  const read = new Set(NAMES.flatMap((name) => live[name]));
  return { needs: was.needs.filter((id) => read.has(id)), running: was.running.filter((id) => read.has(id)), ended: was.ended.filter((id) => read.has(id)) };
}

/** The runs `now` shows that `was` didn't: none on the first layout. */
export function arrived(was: Layout | null, now: Layout): string[] {
  if (was === null) return [];
  const before = new Set(NAMES.flatMap((name) => was[name]));
  return NAMES.flatMap((name) => now[name]).filter((id) => !before.has(id));
}
