// Your agents' words and rules, with no DOM: a new connector token's draft
// and what it lacks, a row's load and state, and a kill's outcome; and the consent page's: which
// targets start checked, an allow's body, and where an app's identity comes from.

import type { AgentKillState, AuthorizationDecision, AuthorizationRequest, ConnectedApp } from '@salsa/api';

import { type MessageKey, t } from '../messages/index.ts';

/** The tools a token may be scoped to, in the tools' order. */
export const TOOLS = ['shell_run', 'shell_write', 'fs_read', 'fs_write', 'wait_event'] as const;

/** One of [`TOOLS`]. */
export type Tool = (typeof TOOLS)[number];

/** The tools among `values`, in the tools' order. */
export function toolsOf(values: readonly string[]): Tool[] {
  return TOOLS.filter((tool) => values.includes(tool));
}

/** The lifetimes offered, in seconds, with their words. */
export const TTLS: readonly (readonly [string, MessageKey])[] = [
  ['3600', 'mine.new.ttl.1h'],
  ['28800', 'mine.new.ttl.8h'],
  ['86400', 'mine.new.ttl.24h'],
];

/** The longest name, in characters. */
export const MAX_NAME = 64;

/** A new token's form. */
export interface TokenDraft {
  readonly name: string;
  readonly tools: readonly string[];
  readonly targets: readonly string[];
  readonly ttl: string;
}

/** What the draft lacks, by its field: a name of 1 to 64 characters with no control character, a
 * tool and a target. The server checks the same, and whether the targets are the person's. */
export function draftErrors(draft: TokenDraft): Partial<Record<'name' | 'tools' | 'targets', string>> {
  const errors: Partial<Record<'name' | 'tools' | 'targets', string>> = {};
  const chars = [...draft.name];
  // eslint-disable-next-line no-control-regex
  if (draft.name.trim() === '' || chars.length > MAX_NAME || /[\u0000-\u001f\u007f-\u009f]/.test(draft.name)) {
    errors.name = t('mine.new.name-required');
  }
  if (draft.tools.length === 0) errors.tools = t('mine.new.tools-required');
  if (draft.targets.length === 0) errors.targets = t('mine.new.targets-required');
  return errors;
}

/** `N sessions · N running commands`: a job (a command an agent left running on a target) in a person's words. */
export function loadText(sessions: number, jobs: number): string {
  return t('mine.load', { sessions: t('mine.sessions', { count: sessions }), jobs: t('mine.jobs', { count: jobs }) });
}

/** The status line after a kill. */
export function killedText(name: string, sessions: number, jobs: number): string {
  return t('mine.killed', { name, sessions: t('mine.sessions', { count: sessions }), jobs: t('mine.jobs', { count: jobs }) });
}

/** A kill's status line `killed`, then the targets where its jobs couldn't be stopped, when the
 * kill names any: the person is told what it didn't reach, as the old page told them. */
export function withUnreached(killed: string, unreached: readonly string[]): string {
  return unreached.length === 0 ? killed : t('kill.unreached', { killed, targets: unreached.join(', ') });
}

/** A row's state: Active, Killed WHEN, or Killed WHEN by WHO when someone else (an admin) did. */
export function stateText(killed: AgentKillState | null, whenText: (at: string) => string): string {
  if (killed === null) return t('mine.state.active');
  const at = whenText(killed.at);
  return killed.liftable ? t('mine.state.killed', { when: at }) : t('mine.state.killed-by', { when: at, who: killed.by_who });
}

// The consent page's rules.

/** The consent answer of `authorization_request_get`. */
export type ConsentAnswer = Extract<AuthorizationRequest, { readonly state: 'consent' }>;

/** The targets that start checked: a narrowed grant's of this app (its `targets`, which
 * `app_list` gives), else every one the answer offers. */
export function initialTargets(answer: ConsentAnswer, apps: readonly ConnectedApp[]): string[] {
  const grant = apps.find((a) => a.client_id === answer.client.client_id);
  const narrowed = grant?.targets ?? null;
  return answer.targets.filter((name) => narrowed === null || narrowed.includes(name));
}

/** An allow's body: plain with every offered target checked, else narrowed to the checked ones. */
export function allowBody(offered: readonly string[], checked: readonly string[]): AuthorizationDecision {
  return checked.length === offered.length ? { decision: 'allow' } : { decision: 'allow', targets: [...checked] };
}

/** Where the app's identity comes from. */
export function kindText(answer: ConsentAnswer): string {
  return answer.client.kind === 'cimd' && answer.client.host !== null
    ? t('consent.kind.cimd', { host: answer.client.host })
    : t('consent.kind.registered');
}
