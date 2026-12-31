// The admin's page headers' actions that open a dialog:
// Users' Invite a person, Roles' Grant a role, LLM providers' Set up a
// provider, Hosted clients' Pre-register a client and Enrolment keys' Make a key are the shell's (its page header), their
// dialogs a chunk's view; Connector tokens' New connector token opens a person's own (Your agents).
// A person's Skills page has its New skill the same way.
// A link elsewhere may ask too: Service principals' and home's Set up a provider, while there is
// none, open LLM providers' dialog on that page.
// A module of the entry's, so that all share it. An ask made while no view listens for it (the
// chunk still loading, or the page still changing) waits for the first that does on the page it
// was made for, and is dropped when the person goes to another page meanwhile: it opens nothing on
// a later visit.

import { useEffect } from 'preact/hooks';

import { onNavigate } from '../navigate.ts';

export type AdminAsk = 'invite' | 'grant' | 'provider' | 'client' | 'token' | 'key' | 'skill';

const listeners = new Map<AdminAsk, Set<() => void>>();
let waiting: { readonly what: AdminAsk; readonly path: string } | null = null;

onNavigate(() => {
  if (waiting !== null && waiting.path !== location.pathname) waiting = null;
});

/** Asks the view that listens for `what` to open its dialog: on this page, or on the page at
 * `path`, where the caller is going. */
export function ask(what: AdminAsk, path: string = location.pathname): void {
  const now = listeners.get(what);
  if (now === undefined || now.size === 0) {
    waiting = { what, path };
    return;
  }
  waiting = null;
  for (const listener of now) listener();
}

/** A link's click handler that asks the view at the link's own page for `what`'s dialog: a plain
 * click only, as another (a new tab) just opens the page. */
export function askOnClick(what: AdminAsk): (e: MouseEvent) => void {
  return (e) => {
    if (e.button === 0 && !(e.ctrlKey || e.metaKey || e.shiftKey || e.altKey)) ask(what, (e.currentTarget as HTMLAnchorElement).pathname);
  };
}

/** Listens for `what` until the returned function is called, calling `open` at once if it was
 * asked for on this page before. */
export function listen(what: AdminAsk, open: () => void): () => void {
  let set = listeners.get(what);
  if (set === undefined) {
    set = new Set();
    listeners.set(what, set);
  }
  set.add(open);
  const pending = waiting;
  if (pending?.what === what) {
    waiting = null;
    if (pending.path === location.pathname) open();
  }
  return () => {
    set.delete(open);
  };
}

/** Calls `open` when the page header asks for `what`, and at once if it asked before. */
export function useAsked(what: AdminAsk, open: () => void): void {
  useEffect(() => listen(what, open), []);
}
