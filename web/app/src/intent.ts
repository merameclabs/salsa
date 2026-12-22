// What a navigation is for, beyond its page: the palette's New task goes to
// Runs to give a task there, and its Invite a person to Users to invite one. The view that does it
// takes the intent once it is ready (its form drawn), whether it was already shown or loads after
// the navigation; an intent its page never took (it failed to load, say) ends with the next
// navigation to another page, so that it never opens a dialog by surprise later.

import { useEffect } from 'preact/hooks';

import { onNavigate } from './navigate.ts';

export type Intent = 'new-task' | 'invite';

let wanted: { readonly what: Intent; readonly at: string } | null = null;
const listeners = new Set<() => void>();
let stopping: (() => void) | null = null;

/** Asks the page now shown (just navigated to) for `what`. */
export function want(what: Intent): void {
  wanted = { what, at: location.pathname };
  stopping ??= onNavigate(() => {
    if (wanted !== null && wanted.at !== location.pathname) wanted = null;
  });
  for (const listener of listeners) listener();
}

/** Calls `act` when `what` is wanted, from when `ready` is true: once for each `want`. */
export function useWanted(what: Intent, ready: boolean, act: () => void): void {
  useEffect(() => {
    if (!ready) return undefined;
    const check = () => {
      if (wanted?.what !== what || wanted.at !== location.pathname) return;
      wanted = null;
      act();
    };
    check();
    listeners.add(check);
    return () => listeners.delete(check);
  }, [ready]);
}
