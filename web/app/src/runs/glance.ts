// A run's row at a glance, with no DOM: its status pill, how long it has run or
// waited for the person, its targets with their kinds, and where the rows stand while the person
// is on the lists. runs/views.tsx renders it, and runs/glance.test.ts holds it. A module of the
// runs view's chunk: the entry has runs/model.ts alone, for the navigation's count.
//
// - **The pill** says the run's state in a word, its colour repeating it: a run that needs the
//   person `warning`, with what for (`Waiting for you: sign in`), one at work `info`, failed, over its budget or killed
//   `danger`, done, stopped, waiting for a change or for its provider (`retrying`) `neutral` (a done
//   run whose last change failed `warning`).
// - **Its time:** how long it has waited for the person, while it does and Salsa knows since when
//   (a confirmation, a reply, a request for a person: `waitedFrom`, the run's `since`, which a
//   restart of the server doesn't reset);
//   how long it has waited for a change, or for its provider; else how long it has run, or ran.
// - **What it did last** (`stepOf`): and for one at work that took no step for two minutes (since
//   it could: a reply or a Confirm it waited for starts them anew), how long it hasn't, or for one
//   whose same step changes nothing how often it took it, so that among several at work the one
//   that hangs is seen.
// - **A check that waited its turn**: a sleeping run's
//   card says how long its last check waited, past when it was due, for the instance's checks a
//   second (`turnOf`).
// - **What its checks see** (`checkOf`): how often Salsa has looked and when last, or since when it
//   can't and why, so that a wait that sees nothing doesn't look like one where nothing has come.
// - **The lists don't move under the person** (`arrange`): while the pointer is on them or the
//   focus is in them, each row stays where it is (its words change in place) and a new run waits;
//   once the person is off them, every run goes to its list, a new one at the top of its own.

import type { Run } from '@salsa/api';

import type { MessageKey, Params } from '../messages/index.ts';
import type { Tone } from '../ds/pill.tsx';
import { ended } from '../workspace/agent-model.ts';
import { type Lists, type Need, type Row, waitedFrom } from './model.ts';

/** The pill of a run that needs the person: what it needs them for. */
function needPill(need: Need): MessageKey {
  if (need.kind !== 'request') return `runs.pill.needs.${need.kind}`;
  switch (need.request.kind) {
    case 'login':
    case '2fa':
    case 'captcha':
    case 'approval':
      return `runs.pill.needs.${need.request.kind}`;
    default:
      return 'runs.pill.needs';
  }
}

/** A run's pill: its tone and its word. */
export function pillOf(row: Row): { readonly tone: Tone; readonly key: MessageKey } {
  if (row.need !== null) return { tone: 'warning', key: needPill(row.need) };
  switch (row.run.state) {
    case 'done':
      // Not green, which would say that it is right: Done is its agent's word, and nobody checked
      // it. One whose last change failed is unfinished, whatever its agent says.
      return row.run.failed_step != null ? { tone: 'warning', key: 'runs.pill.unfinished' } : { tone: 'neutral', key: 'runs.pill.done' };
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
    // A run that ended at once (refused, stopped as it began) ran no time worth a number.
    return { key: end - started < 1000 ? 'runs.time.ran.brief' : 'runs.time.ran', params: { time: spanText(end - started) }, from: run.created_at };
  }
  const slept = run.state === 'sleeping' || run.state === 'retrying' ? at(run.since) : null;
  if (slept !== null && run.since !== null) return { key: run.state === 'retrying' ? 'runs.time.retrying' : 'runs.time.sleeping', params: { time: spanText(now - slept) }, from: run.since };
  return { key: 'runs.time.running', params: { time: spanText(now - started) }, from: run.created_at };
}

/** A run at work that took no step for this long says so: its step hangs, or its model does. */
const STILL = 2 * MINUTE;

/** What a run did last, in words, and whether it gets nowhere: it has taken no step for a while, or takes the same one
 * again and again and nothing changes (a run at work: one
 * that waits, or needs the person, says for what). Null before its first step, and once it is done, when its summary
 * says more; but for a row kept in place (`kept`), which grows and shrinks by no line. */
export function stepOf({ run, need }: Row, now: number, kept: boolean): { readonly key: MessageKey; readonly params: Params; readonly still: boolean } | null {
  const { step } = run;
  if (step === null || (run.state === 'done' && !kept)) return null;
  // A node not updated yet, in a rolling update, sends no `still_from`: since the step, as it says.
  const span = now - (at(step.still_from ?? step.at) ?? now);
  const working = need === null && run.state === 'running';
  const key = working && span >= STILL ? 'runs.step.still' : working && step.again ? 'runs.step.again' : 'runs.step';
  return { key, params: { step: step.text, time: spanText(span), count: step.again ?? 0 }, still: key !== 'runs.step' };
}

/** What a sleeping run's card says when its last check waited its turn a second or more:
 * the instance checks waiting runs so many a second, and
 * many wait. Null when it didn't wait, or doesn't sleep. */
export function turnOf(run: Run): { readonly key: MessageKey; readonly params: Params } | null {
  const waited = run.state === 'sleeping' ? (run.wait?.turn_waited_s ?? null) : null;
  return waited === null ? null : { key: 'runs.turn', params: { time: spanText(waited * SECOND) } };
}

/** What a sleeping run's card says of its checks: how often Salsa has looked and when last, or
 * (`blind`) for how long it hasn't been able to, and why. Null before the first, or when it
 * doesn't sleep. */
export function checkOf(run: Run, now: number): { readonly key: MessageKey; readonly params: Params; readonly blind: boolean } | null {
  const wait = run.state === 'sleeping' ? run.wait : null;
  // A node not updated yet, in a rolling update, sends neither.
  const last = at(wait?.last_check ?? null);
  if (wait === null || last === null) return null;
  const since = at(wait.failing_since ?? null);
  if (since !== null) return { key: 'runs.check.blind', params: { time: spanText(now - since), why: wait.last_failure ?? '' }, blind: true };
  return { key: 'runs.check', params: { count: wait.checks, time: spanText(now - last) }, blind: false };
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
