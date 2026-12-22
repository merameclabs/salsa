// Who is attached: a `Watchers` as the `watchers`
// event and a session's `watchers` carry it, with no DOM, so that no one watches unseen.

import type { WatchersState } from './net/protocol.ts';

export interface WatchersParticipant {
  /** The participant's number in the session. */
  readonly number: number;
  readonly name: string;
  readonly role: 'controller' | 'viewer';
  /** This page's own attachment. */
  readonly you: boolean;
}

export interface WatchersDetail {
  /** Everyone attached, this page included: more than `participants` when the server lists fewer. */
  readonly count: number;
  readonly participants: readonly WatchersParticipant[];
  /** The names of those who started watching since the last `Watchers`: empty for the one that
   * came with the attachment. */
  readonly joined: readonly string[];
}

/** The names `next`, the attachment's newest `Watchers`, announces after `previous`, the one
 * before (none: undefined): none for one that came with the attachment; else each listed number
 * but `you` that `previous` didn't list, or every one but `you` when there was none. */
export function startedWatching(previous: WatchersState | undefined, next: WatchersState): string[] {
  if (next.withAttachment) return [];
  const known = new Set(previous?.numbers ?? []);
  return next.numbers.flatMap((n, i) => (n !== next.you && !known.has(n) ? [next.names[i] ?? ''] : []));
}

/** `next` as the event's detail, after `previous`. */
export function watchersDetail(previous: WatchersState | undefined, next: WatchersState): WatchersDetail {
  return {
    count: next.count,
    participants: next.numbers.map((number, i) => ({
      number,
      name: next.names[i] ?? '',
      role: next.roles[i] === 'controller' ? 'controller' : 'viewer',
      you: number === next.you,
    })),
    joined: startedWatching(previous, next),
  };
}
