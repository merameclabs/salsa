// Navigation: the History API, with real links. `go` pushes (or replaces) a
// URL under /app/ and tells the shell, which renders its route, sets the title and moves the focus
// to the new view's heading (or where `focus` says).
//
// Where the focus goes is told to the listeners with the navigation it is for, and the shell keeps
// it with that navigation's route. It was one module-wide value that `go` set and the shell's
// effect read after paint: an effect still waiting when the next `go` came (a busy page runs input
// before timers) read the next navigation's `keep`, and that navigation's own effect then read
// `heading`, so a tab selected with ArrowLeft lost the focus to the heading and then its session.

import { BASE, type Route, match } from './routes.ts';

/** Where the focus goes after a navigation: the view's heading, home's search, or (a tab selected
 * from the tab list) where it is. */
export type FocusTarget = 'heading' | 'search' | 'keep';

/** Told of each navigation, with where its focus goes: `heading` for Back and Forward. */
type Listener = (focus: FocusTarget) => void;
const listeners = new Set<Listener>();

/** The route the address bar names now. */
export function current(): Route {
  return match(location.pathname, location.search);
}

/** Goes to `url` (a path and query under /app/). */
export function go(url: string, options: { readonly replace?: boolean; readonly focus?: FocusTarget } = {}): void {
  const focus = options.focus ?? 'heading';
  if (options.replace === true) history.replaceState(null, '', url);
  else history.pushState(null, '', url);
  for (const listener of listeners) listener(focus);
}

/** Calls `listener` at each navigation, Back and Forward included. */
export function onNavigate(listener: Listener): () => void {
  const back = () => listener('heading');
  listeners.add(listener);
  window.addEventListener('popstate', back);
  return () => {
    listeners.delete(listener);
    window.removeEventListener('popstate', back);
  };
}

/** A click on a link to the app's own pages navigates in place. */
export function interceptLinks(): () => void {
  const onClick = (e: MouseEvent) => {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    // The link may be in an element's shadow root (home's <salsa-targets>), which the event's
    // target hides: its path has it.
    const link = e.composedPath().find((node) => node instanceof HTMLAnchorElement);
    if (!(link instanceof HTMLAnchorElement) || link.target !== '' || link.hasAttribute('download')) return;
    const url = new URL(link.href);
    if (url.origin !== location.origin || !url.pathname.startsWith(BASE)) return;
    e.preventDefault();
    go(url.pathname + url.search);
  };
  document.addEventListener('click', onClick);
  return () => document.removeEventListener('click', onClick);
}
