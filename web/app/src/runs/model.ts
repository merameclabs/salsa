// The runs view's model, with no DOM: which of a person's runs need them and why,
// the three lists the view shows (those that need the person, then the running ones, then the ended
// ones), and what the banner and the title count of them. runs/views.tsx renders it, and
// runs/model.test.ts holds it.
//
// A run needs the person while it goes on and can't go on without them:
//
// - **a confirmation waits** (`waiting`): an action their policy holds;
// - **its agent waits for their reply** (`asking`): the model asked
//   something in words, and goes on with the answer (`run_message`, in its agent panel);
// - **its agent asks for a person** (its session's request, `pending`): its words are untrusted text;
// - **it is paused** (its session's lease `paused`): no one acts, and the agent waits for the hand-back;
// - **the person holds its desktop** (`person`), or its terminal: the agent waits until they hand it back.
//
// A run ends at its budget (the server stops it there, `budget`), so a run over its budget is an
// ended one: it is listed with the ended, in words that say so, since nothing is left to answer.
// The first two keep the server's order, newest first; Ended has the last to end first, as the
// server's pages of older ones go on.

import type { AgentSession, Run } from '@salsa/api';

import type { MessageKey, Params } from '../messages/index.ts';
import { ended, requestKey, stateKey, stateParams } from '../workspace/agent-model.ts';

/** Why a run needs the person. */
export type Need =
  | { readonly kind: 'confirm'; readonly approval: string }
  | { readonly kind: 'reply' }
  /** `created`: when the agent asked. */
  | { readonly kind: 'request'; readonly request: { readonly kind: string; readonly reason: string; readonly created: string } }
  | { readonly kind: 'paused' }
  /** `on`: the kind of the session the person holds (a run over several targets' own kind is its
   * first target's). */
  | { readonly kind: 'person'; readonly on?: Run['kind'] };

/** One run as the view lists it: the run, why it needs the person (or null), its agent's session
 * (on its first target) while it is open, and every one of its sessions that is open (a run over
 * several targets has one on each). */
export interface Row {
  readonly run: Run;
  readonly need: Need | null;
  readonly session: AgentSession | null;
  readonly open: readonly AgentSession[];
}

/** The view's three lists. */
export interface Lists {
  readonly needs: readonly Row[];
  readonly running: readonly Row[];
  readonly ended: readonly Row[];
}

/** Why `run` needs the person, given its agent's open sessions (one, or one on each of its
 * targets), if any: a confirmation first, then a reply it waits for, then the agent's request on
 * any of them, then a paused session, then one the person holds. */
export function needOf(run: Run, open: readonly AgentSession[]): Need | null {
  if (ended(run)) return null;
  // Its confirmation, or the one nobody answered in time (an older server's run has no `lapsed`).
  const approval = run.waiting ?? run.lapsed?.approval;
  if (run.state === 'waiting' && approval !== undefined) return { kind: 'confirm', approval };
  if (run.state === 'asking') return { kind: 'reply' };
  const asked = open.find((s) => s.request?.state === 'pending')?.request;
  if (asked) return { kind: 'request', request: { kind: asked.kind, reason: asked.reason, created: asked.created } };
  if (open.some((s) => s.lease.state === 'paused')) return { kind: 'paused' };
  const held = open.find((s) => s.lease.state === 'person');
  if (held === undefined) return null;
  return { kind: 'person', on: held.kind === 'ssh' ? 'terminal' : 'desktop' };
}

/** Since when `row`'s run has waited for the person, while it waits for a confirmation, a reply or
 * an agent's request and Salsa knows since when: the run's `since`, which counts from before a
 * restart of the server that the run's wait outlived; else a
 * request's own time. The Runs card, home's Waiting for you and the Inbox all say this one. */
export function waitedFrom(row: Row): string | null {
  const { run, need } = row;
  if (need?.kind === 'request') return run.since ?? need.request.created;
  return need?.kind === 'confirm' || need?.kind === 'reply' ? run.since : null;
}

/** The open session of `run`'s agent, among `sessions`. */
export function sessionOf(run: Run, sessions: readonly AgentSession[]): AgentSession | null {
  if (run.session === null || ended(run)) return null;
  return sessions.find((s) => s.handle === run.session) ?? null;
}

/** The open sessions of `run`'s agent, among `sessions`: each one its RUN lists (a run over several
 * targets has one on each). */
export function openOf(run: Run, sessions: readonly AgentSession[]): AgentSession[] {
  return ended(run) ? [] : sessions.filter((s) => run.sessions.some((o) => o.handle === s.handle));
}

/** `runs` (newest first) in the view's three lists. */
export function lists(runs: readonly Run[], sessions: readonly AgentSession[]): Lists {
  const needs: Row[] = [];
  const running: Row[] = [];
  const done: Row[] = [];
  for (const run of runs) {
    const session = sessionOf(run, sessions);
    const open = openOf(run, sessions);
    const row = { run, need: needOf(run, open), session, open };
    if (row.need !== null) needs.push(row);
    else if (ended(run)) done.push(row);
    else running.push(row);
  }
  return { needs, running, ended: done.sort((a, b) => endOf(b.run) - endOf(a.run)) };
}

/** `rows` with what runs out first at the top: a confirmation by when it expires (`expires`, by
 * the confirmation's id), the soonest first; then the rest, which wait as long as it takes, in the
 * order they came in. Home shows only the first few, and what it leaves out must not be the one
 * that is lost by waiting. */
export function soonestFirst(rows: readonly Row[], expires: (approval: string) => string | undefined): Row[] {
  const at = (row: Row): number => {
    const ms = row.need?.kind === 'confirm' ? Date.parse(expires(row.need.approval) ?? '') : NaN;
    return Number.isNaN(ms) ? Infinity : ms;
  };
  return rows
    .map((row, k) => ({ row, k, at: at(row) }))
    .sort((a, b) => (a.at === b.at ? a.k - b.k : a.at < b.at ? -1 : 1))
    .map((r) => r.row);
}

/** How many runs need the person: the banner's Runs. */
export function needingCount(runs: readonly Run[], sessions: readonly AgentSession[]): number {
  return lists(runs, sessions).needs.length;
}

/** How many runs wait on the person for a reason the confirmations and the requests don't count:
 * paused, held by the person, or put on an action nobody confirmed in time. */
export function blockedCount(runs: readonly Run[], sessions: readonly AgentSession[]): number {
  return lists(runs, sessions).needs.filter((r) => r.need?.kind === 'paused' || r.need?.kind === 'person' || r.run.lapsed != null).length;
}

/** The runs whose agent waits for the person's reply, newest first: the Inbox lists and counts
 * them. */
export function replies(runs: readonly Run[]): readonly Run[] {
  return runs.filter((r) => r.state === 'asking');
}

/** The words of why a run of `kind` needs the person: for a request, Salsa's sentence for its kind
 * ("The agent asks you to sign in."; the agent's own words follow it, as text). */
export function needKey(need: Need, kind: Run['kind'] = 'desktop'): MessageKey {
  switch (need.kind) {
    case 'confirm':
      return 'runs.need.confirm';
    case 'reply':
      return 'runs.need.reply';
    case 'request':
      return requestKey(need.request.kind);
    case 'paused':
      return 'runs.need.paused';
    case 'person':
      return (need.on ?? kind) === 'terminal' ? 'runs.need.person.terminal' : 'runs.need.person';
  }
}

/** How long a run that ended unfinished stays on home's Unfinished: a day, so that what failed
 * overnight is there in the morning. */
export const UNFINISHED_SHOWN_MS = 24 * 60 * 60 * 1000;

/** The runs that ended unfinished (failed, over their budget or killed), and those whose agent
 * says they are done though their last change failed (`failed_step`), in the
 * `UNFINISHED_SHOWN_MS` before `now`, the newest end first (a long run that failed just now before
 * one started later that failed earlier): home lists them, each with why. */
export function unfinishedOf(runs: readonly Run[], now: number): Run[] {
  return lately(runs, now, (r) => unfinished(r) || r.failed_step != null);
}

/** The other runs that ended done in the last day, the newest end first: home names each with what
 * its agent says came of it, since one that says it is done may be wrong. */
export function doneOf(runs: readonly Run[], now: number): Run[] {
  return lately(runs, now, (r) => r.state === 'done' && r.failed_step == null);
}

/** When `run` ended (Unix ms); 0 for one that doesn't say. */
const endOf = (run: Run): number => (run.ended_at === null ? 0 : Date.parse(run.ended_at));

function lately(runs: readonly Run[], now: number, of: (run: Run) => boolean): Run[] {
  return runs.filter((r) => of(r) && now - endOf(r) <= UNFINISHED_SHOWN_MS).sort((a, b) => endOf(b) - endOf(a));
}

/** Whether `run` ended unfinished: it failed, used its budget or was killed. */
export const unfinished = (run: Run): boolean => run.state === 'failed' || run.state === 'budget' || run.state === 'killed';

/** What follows why it ended on the one state line of a run's row kept in place (the Runs view:
 * the run ended while the person was on the lists): for a run that ended unfinished its summary
 * (what its provider answered, its model's last words), so that the person who watches it fail
 * reads why where they look; null for any other, whose row says its state alone until it is in
 * Ended. */
export function keptSummary(run: Run): string | null {
  return unfinished(run) && run.summary !== null && run.summary.trim() !== '' ? run.summary : null;
}

/** Why `run` ended, as its card says it: for a failed run
 * whose reason Salsa knows, whose it is to mend (its provider: an admin's; a target that refused it:
 * whoever looks after it; the model that gave up: no one's, try again); else its state's words.
 * Its `summary` (what the provider answered, the model's last words) follows it. */
export function endedWords(run: Run, admin: boolean): { readonly key: MessageKey; readonly params: Params } {
  if (run.state === 'failed' && run.ended_reason === 'provider') return { key: admin ? 'runs.why.provider.admin' : 'runs.why.provider', params: { provider: run.provider } };
  if (run.state === 'failed' && run.ended_reason === 'turns') return { key: 'runs.why.turns', params: {} };
  if (run.state === 'failed' && run.ended_reason === 'target') return { key: 'runs.why.target', params: {} };
  if (run.state === 'failed' && run.ended_reason === 'model') return { key: 'runs.why.model', params: {} };
  return { key: stateKey(run), params: stateParams(run) };
}
