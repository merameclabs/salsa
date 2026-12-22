// The workspace's model, with no DOM: the open sessions' tabs in opening
// order, and the selected one. The shell holds it, so that the banner's link and the routes see it;
// the workspace's view (loaded with the elements) renders a panel for each tab.
//
// - A target's tab is `t:NAME`, a joined session's `s:ID`: one tab per target, and one per joined
//   session. An admin's unlisted watch of one (invisible monitoring) is `u:ID`, a tab
//   of its own.
// - `open` selects a route's tab when it exists; otherwise it adds it, selected, unless eight are
//   open, when it answers `full` and changes nothing.
// - `close` selects the right neighbour, else the left, else none.
// - A joined session's tab is titled by what it is, once the view has read that (`withJoined`):
//   its target and who opened it. Until then, and for a person who may not read it, by its id.

import { type Route, type SessionKind, type WorkspaceRoute, href } from '../routes.ts';

/** The most sessions a workspace holds: each desktop holds a WebGL context. */
export const MAX_SESSIONS = 8;

/** What a joined session is: its target, and who opened it (`LiveSession`'s `target` and `who`). */
export type Joined = { readonly target: string; readonly who: string };

export interface WorkspaceTab {
  readonly key: string;
  readonly kind: 'target' | 'join';
  /** A target's name, or a joined session's id. */
  readonly name: string;
  /** A join's element, from its link; null for a target until the view reads its kind. */
  readonly sessionKind: SessionKind | null;
  /** A join's session, once the view has read it (the live sessions' readers alone can). */
  readonly joined?: Joined;
  /** An admin's unlisted watch (invisible monitoring): its join asks for one. */
  readonly unlisted?: true;
}

export interface Workspace {
  readonly tabs: readonly WorkspaceTab[];
  readonly selected: string | null;
}

export const EMPTY: Workspace = { tabs: [], selected: null };

/** A workspace route's tab key. */
export function keyOf(route: WorkspaceRoute): string {
  if (route.view === 'session') return `t:${route.target}`;
  return `${route.unlisted === true ? 'u' : 's'}:${route.session}`;
}

/** A tab's route. */
export function routeOf(tab: WorkspaceTab): Route {
  return tab.kind === 'target' || tab.sessionKind === null
    ? { view: 'session', target: tab.name }
    : { view: 'join', session: tab.name, kind: tab.sessionKind, ...(tab.unlisted === true && { unlisted: true as const }) };
}

/** A tab's URL. */
export function hrefOf(tab: WorkspaceTab): string {
  return href(routeOf(tab));
}

/** The selected tab, or null. */
export function selectedTab(ws: Workspace): WorkspaceTab | null {
  return ws.tabs.find((tab) => tab.key === ws.selected) ?? null;
}

export type Opened = { readonly result: 'opened' | 'selected'; readonly ws: Workspace } | { readonly result: 'full'; readonly ws: Workspace };

/** Opens `route`'s tab: selects it when it exists, else adds it selected, unless the workspace is
 * full. */
export function open(ws: Workspace, route: WorkspaceRoute): Opened {
  const key = keyOf(route);
  if (ws.tabs.some((tab) => tab.key === key)) return { result: 'selected', ws: { ...ws, selected: key } };
  if (ws.tabs.length >= MAX_SESSIONS) return { result: 'full', ws };
  const tab: WorkspaceTab =
    route.view === 'session'
      ? { key, kind: 'target', name: route.target, sessionKind: null }
      : { key, kind: 'join', name: route.session, sessionKind: route.kind, ...(route.unlisted === true && { unlisted: true as const }) };
  return { result: 'opened', ws: { tabs: [...ws.tabs, tab], selected: key } };
}

/** Selects `key` when it is a tab. */
export function select(ws: Workspace, key: string): Workspace {
  return ws.tabs.some((tab) => tab.key === key) ? { ...ws, selected: key } : ws;
}

/** Closes `key`; when it was selected, its right neighbour is, else its left, else none. */
export function close(ws: Workspace, key: string): Workspace {
  const at = ws.tabs.findIndex((tab) => tab.key === key);
  if (at < 0) return ws;
  const tabs = ws.tabs.filter((tab) => tab.key !== key);
  if (ws.selected !== key) return { tabs, selected: ws.selected };
  return { tabs, selected: (tabs[at] ?? tabs[at - 1])?.key ?? null };
}

/** Says what a join's tab's session is, once the view has read it. */
export function withJoined(ws: Workspace, key: string, joined: Joined): Workspace {
  return { ...ws, tabs: ws.tabs.map((tab) => (tab.key === key && tab.kind === 'join' ? { ...tab, joined } : tab)) };
}

/** What the route's tab joined, when it is a join whose session has been read. */
export function joinedOf(ws: Workspace, route: Route): Joined | null {
  if (route.view !== 'join') return null;
  return ws.tabs.find((tab) => tab.key === keyOf(route))?.joined ?? null;
}

/** Sets a target tab's kind once the view has read it. */
export function withKind(ws: Workspace, key: string, sessionKind: SessionKind): Workspace {
  return { ...ws, tabs: ws.tabs.map((tab) => (tab.key === key ? { ...tab, sessionKind } : tab)) };
}
