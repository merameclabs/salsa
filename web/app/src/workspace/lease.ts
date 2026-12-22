// The input lease in the app, with no DOM: what a watching tab's lease bar and
// the agent panel say of who acts on an agent's session, which of Pause, Take over and Hand back
// they offer, and the agent's request for a person. Both change the lease through the API's
// `agent_session_lease`.
//
// - **Take over** names a watching attachment's slot (its status's `viewer`). The agent panel isn't
//   one: its Take over selects or opens the session's tab and asks that tab to take over once it
//   watches (`askTakeOver`; a new tab claims it with `claimTakeOver`, an open one hears it with
//   `onTakeOverAsked`). The request is that one tab's, used once; one no tab took is dropped.
// - **The agent's request** reads as Salsa's sentence for its kind, then the agent's words as text
//   under a label that says whose they are.
// - **The person's hand wins**: on a watching tab of an agent's desktop
//   that no person holds, a pointer press or a key on the desktop takes over at once, as Take over
//   does, and isn't sent itself; Escape twice within `ESCAPE_TWICE_MS` pauses the agent. Moving the
//   pointer does nothing, nor does a modifier alone or the escape chord, the way out of the
//   desktop's keyboard. One that another person holds is taken only by Take over: a stray click
//   never takes it from them. The person's `input_takes_over` preference turns both off.

import { type MessageKey, t } from '../messages/index.ts';

import { requestKey } from './agent-model.ts';

export { requestKey };

export type LeaseState = 'agent' | 'paused' | 'person';

/** The words of the lease, as an attachment with `role` (or the panel, which drives nothing) sees it. */
export function leaseKey(state: LeaseState, role: 'controller' | 'viewer' | null): MessageKey {
  if (state === 'agent') return 'lease.state.agent';
  if (state === 'paused') return 'lease.state.paused';
  return role === 'controller' ? 'lease.state.yours' : 'lease.state.other';
}

/** Which of Pause, Take over and Hand back a lease offers to an attachment with `role`. */
export interface LeaseButtons {
  readonly pause: boolean;
  readonly takeOver: boolean;
  readonly handBack: boolean;
}

export function leaseButtons(state: LeaseState, role: 'controller' | 'viewer' | null): LeaseButtons {
  const holds = state === 'person' && role === 'controller';
  return { pause: state === 'agent', takeOver: !holds, handBack: state !== 'agent' };
}

/** Whether a press or a key on a watching tab's desktop takes the session over (or Escape twice
 * pauses it): the person's preference is on, the tab watches the agent's desktop, and no person
 * holds it (the agent does, or it is paused). */
export function handTakes(state: LeaseState, role: 'controller' | 'viewer' | null, watching: boolean, on: boolean): boolean {
  return on && watching && role === 'viewer' && state !== 'person';
}

/** How long two Escapes may be apart and still pause. */
export const ESCAPE_TWICE_MS = 1000;

/** The keys that are only modifiers, which change nothing alone. */
const MODIFIERS = new Set(['Control', 'Shift', 'Alt', 'AltGraph', 'Meta', 'OS', 'CapsLock', 'NumLock', 'ScrollLock', 'Fn']);

/** What a key down on a desktop `handTakes` holds for does: Escape counts towards a pause, a
 * modifier alone and the escape chord (`chord`, the key's own, from `chordOf`) go on as before, and
 * any other takes over. */
export function handKey(key: string, chord: string | null, escapeChord: string): 'escape' | 'pass' | 'take' {
  if (key === 'Escape') return 'escape';
  if (MODIFIERS.has(key) || (chord !== null && chord === escapeChord)) return 'pass';
  return 'take';
}

/** Whether the agent's request for a person makes the tab say "needs you": while the attachment
 * is open and no person holds the session (once one took it over, the request is being done, as
 * the agent panel's `asksOf` says too). */
export function leaseAsks(
  lease: { readonly state: string; readonly request?: { readonly kind: string; readonly reason: string } | null } | null,
  open: boolean,
): boolean {
  return open && lease !== null && lease.request != null && lease.state !== 'person';
}

/** What a watching tab shows under its lease bar of the agent's request for a person, while the
 * attachment is open: Salsa's sentence for its kind, the label that says whose the words are, and
 * the agent's reason as it gave it (text, never markup); `null` without a request, or once the
 * attachment isn't open. */
export function leaseRequestView(
  request: { readonly kind: string; readonly reason: string } | null | undefined,
  open: boolean,
): { readonly what: string; readonly label: string; readonly reason: string } | null {
  if (request == null || !open) return null;
  return { what: t(requestKey(request.kind)), label: t('lease.request.words'), reason: request.reason };
}

/** The agent session's handle a watch's id names: the id up to its `/` (a tty job's is
 * `HANDLE/JOB`). */
export function leaseHandle(watchId: string): string {
  const slash = watchId.indexOf('/');
  return slash < 0 ? watchId : watchId.slice(0, slash);
}

/** The sessions whose next tab to open is to take over once it watches. */
const pending = new Set<string>();
/** The open tabs of each session, each with what it does when a take-over is asked of it. */
const open = new Map<string, Set<() => void>>();

/** Asks the tab of `handle` to take over once it watches. An open tab is asked at once (true);
 * else the next tab of `handle` to open is (false), unless `forgetTakeOver` drops the request
 * first, as the agent panel does at the next navigation: a request no tab took never makes a
 * later tab, one that was only asked to watch, take over. */
export function askTakeOver(handle: string): boolean {
  const tabs = open.get(handle);
  if (tabs !== undefined && tabs.size > 0) {
    for (const take of tabs) take();
    return true;
  }
  pending.add(handle);
  return false;
}

/** Drops a take-over of `handle` that no tab took. */
export function forgetTakeOver(handle: string): void {
  pending.delete(handle);
}

/** Whether a take-over was asked of the tab of `handle` that opens now: once, as it first renders,
 * and the request is that tab's from then on. */
export function claimTakeOver(handle: string): boolean {
  return pending.delete(handle);
}

/** Calls `take` at each take-over of `handle` asked while its tab is open; returns its leaving. */
export function onTakeOverAsked(handle: string, take: () => void): () => void {
  let tabs = open.get(handle);
  if (tabs === undefined) {
    tabs = new Set();
    open.set(handle, tabs);
  }
  const mine = tabs;
  mine.add(take);
  return () => {
    mine.delete(take);
    if (mine.size === 0 && open.get(handle) === mine) open.delete(handle);
  };
}
