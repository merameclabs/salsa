// The agent panel's model (Agents in the app): which run a tab shows, and what a run's state says.
// No DOM: the panel (agent.tsx) and the Runs view use it, and agent-model.test.ts holds it. What a
// run's events say (its steps, its lease, what a person watches) is @salsa/elements' `<salsa-agent>`'s
// (its agent-model.ts), which the panel is.

import type { Run } from '@salsa/api';

import type { MessageKey, Params } from '../messages/index.ts';
import { when } from '../when.ts';

/** The most characters of a task or a message (`RunRequest.task`, `RunMessage.text`): the server
 * counts them as code points, after trimming. */
export const MAX_TEXT = 4000;

/** A task or a message too long to send: `agent.text.long`'s params, which name the limit, said
 * where it is typed rather than the server's 413 or 400 for it; null when it fits. */
export function tooLong(text: string): Params | null {
  const chars = [...text.trim()].length;
  if (chars <= MAX_TEXT) return null;
  return { chars: chars.toLocaleString('en'), max: MAX_TEXT.toLocaleString('en') };
}

/** The most words, and characters, of a task where a control or a sentence names its run by it. */
const TASK_WORDS = 6;
const TASK_CHARS = 40;

/** A run's task by its first words (six, and at most forty characters, "…" where it is cut), where
 * a control's name or a sentence names the run: two runs on one target are told apart by them, and
 * a task of 4,000 characters isn't read out whole. */
export function taskWords(task: string): string {
  const words = task.trim().split(/\s+/).filter((w) => w !== '');
  let text = words.slice(0, TASK_WORDS).join(' ');
  let cut = words.length > TASK_WORDS;
  const chars = [...text];
  if (chars.length > TASK_CHARS) {
    text = chars.slice(0, TASK_CHARS).join('').trimEnd();
    cut = true;
  }
  return cut ? `${text.replace(/[\s.,;:!?…]+$/u, '')}…` : text;
}

/** The params of the names of a run's controls and of what is said of it: its target, and its task
 * by its first words (`taskWords`). */
export function runWords(run: Pick<Run, 'target' | 'task'>, target: string = run.target): Params {
  return { target, task: taskWords(run.task) };
}

/** The states a run ends in. */
export const ENDED: readonly Run['state'][] = ['done', 'failed', 'stopped', 'budget', 'killed'];

export function ended(run: Run): boolean {
  return ENDED.includes(run.state);
}

/** The run of `runs` that opened the session `handle` (on any of its targets), if one did: a
 * joined agent session's run, whose end the session says once it ends. */
export function runOfSession(runs: readonly Run[], handle: string): Run | null {
  return runs.find((r) => r.session === handle || r.sessions.some((s) => s.handle === handle)) ?? null;
}

/** The target `run`'s session `handle` is on: for a run over several targets, the watched one's,
 * not the run's first; the run's target when its sessions don't name it. */
export function targetOfSession(run: Run, handle: string): string {
  return run.sessions.find((s) => s.handle === handle)?.target ?? run.target;
}

/** What a session of `run` says once the run ended, in a sentence ("The agent’s run on dev-vnc has
 * ended."): what Salsa knows, since that its task is done is the agent's word; null while it goes on. */
export function endKey(run: Run): MessageKey | null {
  switch (run.state) {
    case 'done':
      return run.failed_step != null ? 'session.ended.run.unfinished' : 'session.ended.run.done';
    case 'failed':
      return 'session.ended.run.failed';
    case 'stopped':
      return 'session.ended.run.stopped';
    case 'budget':
      return 'session.ended.run.budget';
    case 'killed':
      return 'session.ended.run.killed';
    default:
      return null;
  }
}

/** The run a target's tab shows: the newest of its runs on that target (one of its targets, for a
 * run over several), if any. */
export function runFor(runs: readonly Run[], target: string): Run | null {
  return runs.find((r) => r.targets.includes(target)) ?? null;
}

/** What a person watches of a run: the id a watch joins, and the kind of session it is. */
export interface Watch {
  readonly id: string;
  readonly kind: 'desktop' | 'terminal';
}

/** The status line's message for a run's state. */
export function stateKey(run: Run): MessageKey {
  if (run.state === 'done' && run.failed_step != null) return 'agent.state.unfinished';
  return run.state === 'sleeping' && run.wait === null ? 'agent.state.running' : `agent.state.${run.state}`;
}

/** The words a run's state message takes: a sleeping run's wait, what it waits for (the model's
 * words) and until when. */
export function stateParams(run: Run): Params {
  return run.wait === null ? {} : { what: run.wait.what, until: when(run.wait.until) };
}

/** A server's reason (`you have 16 runs going…`) as a sentence of the panel's: its first letter a
 * capital, a full stop at its end. */
export function sentence(detail: string): string {
  const text = detail.trim();
  if (text === '') return '';
  const [first = ''] = text;
  const rest = text.slice(first.length);
  return `${first.toUpperCase()}${rest}${/[.!?…]$/.test(text) ? '' : '.'}`;
}

/** Salsa's sentence for a request's kind; a kind this app doesn't know reads as `other`'s. */
export function requestKey(kind: string): MessageKey {
  switch (kind) {
    case 'captcha':
    case '2fa':
    case 'login':
    case 'approval':
      return `lease.request.${kind}`;
    default:
      return 'lease.request.other';
  }
}
