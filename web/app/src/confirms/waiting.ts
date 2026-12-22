// What waits for the person: their pending confirmations, and their
// agents' pending requests for a person (MCP's `request_human`), read by
// one poller for the whole app, so that the banner's Inbox and the tab's title count them wherever
// the person is, and the inbox lists the same confirmations. A request counts while it is
// `pending`: once a person takes it (`taken`), or it ends (done, declined, expired, its session
// closed), no one is waited for. The shell starts it once a user is signed in and stops it at the
// sign-out; it reads at once, and after each decision (`refresh`). A read that answers 401 tells
// the shell the sign-in ended.
//
// It follows `waiting_get`: one read of the three lists,
// which, asked with the version it gave last, waits up to [`WAITING_WAIT_MS`] for a change and
// answers as soon as one comes. An answer to a version carries only what changed from it
// (`merged`): a list unchanged null, and of the runs those that changed, with every run's id. On a
// person's slow link, every run at each change of one (about 37 kB with a few dozen runs, every
// second or two with many agents) took the link from their desktop's video. While the page is visible a wait is always on its way, so a change
// shows at once (another node's within a second), and a page where nothing
// changes asks once every 25 s: the three reads every 2 s it replaced were about 7 kbit/s each way,
// more than a whole idle session of Guacamole's. A hidden page asks no more once its wait has answered, and reads at once when it
// shows again. A failed read is tried again after [`WAITING_RETRY_MS`].
//
// The person's runs are read with them, for the runs view and the banner's Runs:
// which runs need the person (runs/model.ts), and how many of those wait on them for a reason the
// confirmations and the requests don't already count (paused, or their desktop held by the person:
// the agent can't go on until it is handed back), which the title counts too.
//
// A run whose agent waits for the person's reply (`asking`) is counted with
// what the Inbox counts (`replies`), and the Inbox lists it.

import type { AgentSession, Approval, Run, Waiting as Answer } from '@salsa/api';

import { api, signedOut } from '../api.ts';
import { t } from '../messages/index.ts';
import { blockedCount, needingCount, replies } from '../runs/model.ts';
import { runOfSession, targetOfSession } from '../workspace/agent-model.ts';

/** How long a read with the version waits for a change: `waiting_get`'s most. */
export const WAITING_WAIT_MS = 25_000;

/** How long after a failed read the next one goes: the old poll's 2 s. */
export const WAITING_RETRY_MS = 2000;

/** The pending confirmations, newest first, and how many of the agents' requests for a person are
 * pending, once read. */
export type Waiting =
  | { readonly state: 'loading' }
  | { readonly state: 'error' }
  | {
      readonly state: 'ready';
      readonly items: readonly Approval[];
      readonly requests: number;
      /** The person's runs, newest first (every one going, and the newest that ended), and their
       * agents' open sessions: the runs view's. */
      readonly runs: readonly Run[];
      readonly sessions: readonly AgentSession[];
      /** `run_list`'s cursor of their older ended runs, when there are more than `runs` holds:
       * the runs view's Ended list reads them a page at a time. None: none. */
      readonly endedCursor?: string | null;
    };

/** What the banner and the title count: the confirmations and the requests that wait, the runs
 * whose agent waits for the person's reply (`replies`), the runs that wait on the person for
 * another reason (`blocked`), and every run that needs them (`runs`, the banner's Runs). */
export interface Counts {
  readonly confirms: number;
  readonly requests: number;
  readonly replies: number;
  readonly blocked: number;
  readonly runs: number;
}

export const NO_COUNTS: Counts = { confirms: 0, requests: 0, replies: 0, blocked: 0, runs: 0 };

/** The lists as `waiting_get` gave them, what its next answer's nulls and run ids refer to. */
export interface Lists {
  readonly approvals: readonly Approval[];
  readonly sessions: readonly AgentSession[];
  readonly runs: readonly Run[];
  readonly endedCursor: string | null;
}

/** What `answer` makes of the lists the page `had` (none: none yet): a list it gives is as it
 * gives it, and a null one as the page had it; its runs, with `run_ids`, are the runs that changed,
 * each other id being a run the page had. Null when it can't be read without what the page hasn't
 * (a null list, or an id that is no run of either): a read of every list puts that right. */
export function merged(had: Lists | null, answer: Answer): Lists | null {
  const approvals = answer.approvals ?? had?.approvals;
  const sessions = answer.sessions ?? had?.sessions;
  if (approvals === undefined || sessions === undefined) return null;
  if (answer.runs === null) return had === null ? null : { approvals, sessions, runs: had.runs, endedCursor: had.endedCursor };
  const endedCursor = answer.ended_cursor ?? null;
  // Every run (a stub of a test's may leave the ids out).
  const ids = answer.run_ids ?? null;
  if (ids === null) return { approvals, sessions, runs: answer.runs, endedCursor };
  const known = new Map<string, Run>();
  for (const run of had?.runs ?? []) known.set(run.id, run);
  for (const run of answer.runs) known.set(run.id, run);
  const runs: Run[] = [];
  for (const id of ids) {
    const run = known.get(id);
    if (run === undefined) return null;
    runs.push(run);
  }
  return { approvals, sessions, runs, endedCursor };
}

/** Whether `answer` says nothing changed: the version alone. */
function unchanged(answer: Answer): boolean {
  return answer.approvals === null && answer.sessions === null && answer.runs === null;
}

/** How many of `sessions` have a request for a person that no one has taken yet. */
export function pendingRequests(sessions: readonly AgentSession[]): number {
  return sessions.filter((s) => s.request?.state === 'pending').length;
}

/** How many things wait for the person: what the badge and the title count. */
export function waitingCount(w: Waiting): Counts {
  if (w.state !== 'ready') return NO_COUNTS;
  return {
    // What they decide: not their own agent's held for an approver (approver role).
    confirms: w.items.filter((a) => a.may_decide).length,
    requests: w.requests,
    replies: replies(w.runs).length,
    blocked: blockedCount(w.runs, w.sessions),
    runs: needingCount(w.runs, w.sessions),
  };
}

/** Whether two counts are the same. */
export function sameCounts(a: Counts, b: Counts): boolean {
  return a.confirms === b.confirms && a.requests === b.requests && a.replies === b.replies && a.blocked === b.blocked && a.runs === b.runs;
}

let current: Waiting = { state: 'loading' };
const listeners = new Set<(w: Waiting) => void>();
let timer: ReturnType<typeof setTimeout> | null = null;
let running = false;
let asked = 0;
/** The read on its way, a wait or not: aborted when another replaces it. */
let inFlight: AbortController | null = null;
/** The version of what was read last, and the lists it is of. */
let version: string | null = null;
let lists: Lists | null = null;
let onSignedOut: () => void = () => {};

/** Those waiting for the end of the next read (`readNow`). */
let settled: ((w: Waiting) => void)[] = [];

function publish(w: Waiting): void {
  current = w;
  for (const listener of listeners) listener(w);
}

/** A read ended: those waiting for one have what was read (or kept, when it failed). */
function settle(): void {
  const waiting = settled;
  settled = [];
  for (const done of waiting) done(current);
}

/** Asks `waiting_get` what changed from `after` (none: every list), waiting for a change when
 * `wait`. */
function ask(after: string | null, wait = false): void {
  if (timer !== null) clearTimeout(timer);
  timer = null;
  inFlight?.abort();
  const controller = new AbortController();
  inFlight = controller;
  const seq = ++asked;
  const query = after === null ? {} : wait ? { after, wait_ms: WAITING_WAIT_MS } : { after };
  api.waitingGet(query, { signal: controller.signal }).then(
    (answer) => {
      if (!running || seq !== asked) return;
      inFlight = null;
      const now = merged(after === null ? null : lists, answer);
      if (now === null) {
        // What it left out isn't what this page has: every list.
        ask(null);
        return;
      }
      version = answer.version;
      // A read at once shows what it read, unchanged too: what was shown may be ahead of it (a
      // confirmation `decided` hid, whose decision failed).
      const changed = !wait || lists === null || !unchanged(answer) || current.state !== 'ready';
      lists = now;
      if (changed) {
        publish({ state: 'ready', items: now.approvals, requests: pendingRequests(now.sessions), runs: now.runs, sessions: now.sessions, endedCursor: now.endedCursor });
      }
      settle();
      follow();
    },
    (e: unknown) => {
      if (!running || seq !== asked) return;
      inFlight = null;
      if (signedOut(e)) {
        stop();
        onSignedOut();
        return;
      }
      // A failed read keeps what was shown; the next one may succeed.
      if (current.state !== 'ready') publish({ state: 'error' });
      settle();
      timer = setTimeout(() => (document.visibilityState === 'visible' ? refresh() : undefined), WAITING_RETRY_MS);
    },
  );
}

/** Waits for the next change while the page is visible; a hidden page reads again when shown. */
function follow(): void {
  if (running && document.visibilityState === 'visible') ask(version, true);
}

/** Reads what waits now (what changed from what was read last); a wait for the next change
 * follows it. */
export function refresh(): void {
  if (running) ask(version);
}

/** Reads what waits now, unless a read is already on its way: what a page that has just shown
 * asks, which that read answers as well (home's and the shell's first reads
 * were two of each). After something the person did, `refresh`: a read on its way may be from
 * before it. */
export function refreshIfIdle(): void {
  if (inFlight === null) refresh();
}

/** What waits as of now: a read at once (of what changed, a few bytes when nothing did), then
 * what it read, or what was kept when it failed. What a page that needs the person's runs as they
 * are reads, rather than a list of its own (a target's agent panel: its read of 200 runs took 12 s
 * on a slow link). Not following (signed out): what there is. */
export function readNow(): Promise<Waiting> {
  if (!running) return Promise.resolve(current);
  return new Promise((done) => {
    settled.push(done);
    refresh();
  });
}

/** Shown again: a read at once, unless one is on its way (a wait that began while visible). */
function visible(): void {
  if (document.visibilityState === 'visible' && inFlight === null) refresh();
}

/** Starts reading, for a signed-in person; `signedOutThen` runs when a read answers 401. */
export function start(signedOutThen: () => void): void {
  onSignedOut = signedOutThen;
  if (running) return;
  running = true;
  document.addEventListener('visibilitychange', visible);
  refresh();
}

/** Stops reading, and forgets what was read. */
export function stop(): void {
  running = false;
  asked += 1;
  if (timer !== null) clearTimeout(timer);
  timer = null;
  inFlight?.abort();
  inFlight = null;
  version = null;
  lists = null;
  document.removeEventListener('visibilitychange', visible);
  publish({ state: 'loading' });
  settle();
}

/** What was read last. */
export function waiting(): Waiting {
  return current;
}

/** What the joined session `id` is when it is one of the person's own agents' (a desktop's watch,
 * or a terminal job's): its target, and its run's task (else its agent's name); null otherwise.
 * A join's tab and heading say this, not the id. */
export function ownJoined(w: Waiting, id: string): { readonly target: string; readonly who: string } | null {
  if (w.state !== 'ready') return null;
  const session = w.sessions.find((s) => s.watch === id || s.jobs.some((j) => j.watch === id));
  if (session !== undefined) return { target: session.target, who: agentOf(session, w.runs) };
  // Its session gone (a tab restored by a reload after its run ended): named by the run that
  // opened it, on the watched session's own target.
  const handle = id.split('/')[0] ?? id;
  const run = runOfSession(w.runs, handle);
  return run === null ? null : { target: targetOfSession(run, handle), who: run.task };
}

/** The grace holds that wait now on the agent's session `handle`: the
 * pending confirmations with a grace of its agent on its target, oldest first. */
export function gracesOf(w: Waiting, handle: string): readonly Approval[] {
  if (w.state !== 'ready') return [];
  const session = w.sessions.find((s) => s.handle === handle);
  if (session === undefined) return [];
  return w.items.filter((a) => a.grace_until !== null && a.status === 'pending' && a.agent.id === session.agent && a.target === session.target).reverse();
}

/** The grace hold that waits now on agent run `run`'s call, of `items` newest first: the oldest
 * pending one of its agent, else null (its row in the runs counts it down). */
export function graceOfRun(items: Iterable<Approval>, run: string): Approval | null {
  let oldest: Approval | null = null;
  for (const a of items) {
    if (a.grace_until !== null && a.status === 'pending' && a.agent.kind === 'run' && a.agent.id.startsWith(`${run}/for:`)) oldest = a;
  }
  return oldest;
}

/** Who an agent's session is in words: its run's task when one of `runs` opened it ("Renew the
 * licence"), else its agent's name (an app's, a token's), never the run's id. */
export function agentOf(session: AgentSession, runs: readonly Run[]): string {
  return runOfSession(runs, session.handle)?.task ?? session.agent_name;
}

/** What the Inbox says of an agent's session, in a sentence or a control's name: of a run's, the
 * run by its task, quoted ("Paused the run “Check the disk” on dev-ssh"), and of an app's or a
 * token's, its agent by name ("Paused nightly on dev-ssh"). A task is no agent's name: put where
 * one goes, the sentence read wrongly. */
export function sessionSays(what: 'paused' | 'handed-back' | 'pause' | 'hand-back' | 'watch', session: AgentSession, runs: readonly Run[]): string {
  const target = session.target;
  const task = runOfSession(runs, session.handle)?.task;
  if (task === undefined) {
    const agent = session.agent_name;
    if (what === 'paused') return t('inbox.sessions.paused', { agent, target });
    if (what === 'handed-back') return t('inbox.sessions.handed-back', { agent, target });
    if (what === 'pause') return t('inbox.sessions.pause.label', { agent, target });
    if (what === 'hand-back') return t('inbox.sessions.hand-back.label', { agent, target });
    return t('inbox.sessions.watch.label', { agent, target });
  }
  if (what === 'paused') return t('inbox.sessions.run-paused', { task, target });
  if (what === 'handed-back') return t('inbox.sessions.run-handed-back', { task, target });
  if (what === 'pause') return t('inbox.sessions.run-pause.label', { task, target });
  if (what === 'hand-back') return t('inbox.sessions.run-hand-back.label', { task, target });
  return t('inbox.sessions.run-watch.label', { task, target });
}

/** Calls `listener` at each read; returns its removal. */
export function onWaiting(listener: (w: Waiting) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Takes `id` out of what is shown at once (it was decided here), until the next read. */
export function decided(id: string): void {
  if (current.state === 'ready') publish({ ...current, items: current.items.filter((a) => a.id !== id) });
  refresh();
}

/** The count a badge shows: none at 0, and `99+` above 99, so that it never needs more room. */
export function badgeText(n: number): string {
  if (n <= 0) return '';
  return n > 99 ? '99+' : String(n);
}

/** How many things wait for the person: the confirmations, the requests, the replies, and the
 * runs blocked on them, each once (a run's confirmation is a confirmation, its agent's request a
 * request). */
export function pendingCount(counts: Counts): number {
  return counts.confirms + counts.requests + counts.replies + counts.blocked;
}

/** What the banner's Inbox counts: the confirmations, the requests and the replies it lists. */
export function inboxCount(counts: Pick<Counts, 'confirms' | 'requests' | 'replies'>): number {
  return counts.confirms + counts.requests + counts.replies;
}

/** The tab's title on `page`: the count of what waits before it while anything does, so that it
 * shows from another tab. */
export function appTitle(page: string, counts: Counts): string {
  const pending = pendingCount(counts);
  return pending > 0 ? t('app.title.waiting', { page, n: badgeText(pending) }) : t('app.title', { page });
}

/** What waits for the person, in words, for the Inbox link's name: `1 confirmation waits for you,
 * 2 agents ask for you, 1 agent waits for your reply`, each part only while it counts something. */
export function waitingWords(counts: Pick<Counts, 'confirms' | 'requests' | 'replies'>): string {
  const parts: string[] = [];
  if (counts.confirms > 0) parts.push(t('nav.inbox.confirms', { count: counts.confirms }));
  if (counts.requests > 0) parts.push(t('nav.inbox.requests', { count: counts.requests }));
  if (counts.replies > 0) parts.push(t('nav.inbox.replies', { count: counts.replies }));
  return parts.join(', ');
}

/** The runs that need the person, in words, for the Runs link's name: `2 runs need you`, or ''. */
export function runsWords(counts: Pick<Counts, 'runs'>): string {
  return counts.runs > 0 ? t('nav.runs.need', { count: counts.runs }) : '';
}

/** What to say when more waits for the person than did: every part that counts
 * something now, as the Inbox's and Runs' names say it, when the Inbox's count or Runs' rose from
 * `before` to `now`; '' when neither did. A count that falls, or stays, says nothing. */
export function risen(before: Counts, now: Counts): string {
  if (inboxCount(now) <= inboxCount(before) && now.runs <= before.runs) return '';
  return [waitingWords(now), runsWords(now)].filter((words) => words !== '').join(', ');
}
