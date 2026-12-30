// The app's routes
// (the live sessions and the audit log; agents'
// access, an admin's and a person's; the consent page; the inbox and a confirmation), with no DOM: the route a URL names, the
// URL of a route, which need a user, and `return_to`, by the server's own rule.

import type { MessageKey } from './messages/index.ts';
import { type AuditFilter, auditFilterOf, auditFilterQuery } from './audit.ts';
import { type RecordingFilter, filterOf, filterQuery } from './recordings.ts';

export type Route =
  // `folder` (`?folder=`): the folder browsed, its path; absent at the top.
  | { readonly view: 'home'; readonly q: string; readonly folder?: string }
  | { readonly view: 'sign-in'; readonly returnTo: string | null; readonly loginError: string | null }
  // `focus: 'agent'` (`?focus=agent`): the target's agent panel shows with the keyboard in it, rather
  // than in the session (a run's Reply and Steps in the Inbox and Runs).
  // `run` (`&run=ru-` and 24 lowercase hex characters, with `focus` only): the panel shows that run of the target's, not its newest
  // (a run that sleeps for days needn't be the newest on its target).
  | { readonly view: 'session'; readonly target: string; readonly focus?: 'agent'; readonly run?: string }
  | { readonly view: 'join'; readonly session: string; readonly kind: SessionKind; readonly unlisted?: true }
  | { readonly view: 'preferences' }
  | { readonly view: 'mine' }
  | { readonly view: 'consent'; readonly id: string }
  | { readonly view: 'inbox' }
  | { readonly view: 'runs' }
  | { readonly view: 'skills' }
  | { readonly view: 'confirm'; readonly id: string }
  | { readonly view: 'gallery' }
  | { readonly view: 'admin-targets'; readonly q: string; readonly folder?: string }
  | { readonly view: 'admin-new'; readonly from: string | null }
  | { readonly view: 'admin-target'; readonly name: string }
  | { readonly view: 'admin-keys' }
  | { readonly view: 'admin-users'; readonly q: string }
  | { readonly view: 'admin-user'; readonly id: string }
  | { readonly view: 'admin-roles' }
  | { readonly view: 'admin-agents' }
  | { readonly view: 'admin-agent-new' }
  | { readonly view: 'admin-policy' }
  | { readonly view: 'admin-clients' }
  | { readonly view: 'admin-providers' }
  | { readonly view: 'admin-tokens' }
  | { readonly view: 'admin-settings' }
  | { readonly view: 'admin-nodes' }
  | { readonly view: 'admin-operations' }
  | { readonly view: 'first-run' }
  | { readonly view: 'invite' }
  | { readonly view: 'recordings'; readonly filter: RecordingFilter }
  // `run`: the steps of the run it is a session of are beside it; `at` (ms since the epoch): the
  // moment it is shown at.
  | { readonly view: 'recording'; readonly id: string; readonly run?: string; readonly at?: number }
  | { readonly view: 'live' }
  | { readonly view: 'audit'; readonly filter: AuditFilter }
  | { readonly view: 'not-found' };

/** Every view, once: an object, so that the type checker fails for a view left out of it or one
 * that isn't a view. `app-a11y.spec.ts` runs axe on each, and fails for one it didn't. */
const EVERY_VIEW = {
  home: true,
  'sign-in': true,
  session: true,
  join: true,
  preferences: true,
  mine: true,
  consent: true,
  inbox: true,
  runs: true,
  skills: true,
  confirm: true,
  gallery: true,
  'admin-targets': true,
  'admin-new': true,
  'admin-target': true,
  'admin-keys': true,
  'admin-users': true,
  'admin-user': true,
  'admin-roles': true,
  'admin-agents': true,
  'admin-agent-new': true,
  'admin-policy': true,
  'admin-clients': true,
  'admin-providers': true,
  'admin-tokens': true,
  'admin-settings': true,
  'admin-nodes': true,
  'admin-operations': true,
  'first-run': true,
  invite: true,
  recordings: true,
  recording: true,
  live: true,
  audit: true,
  'not-found': true,
} satisfies Record<Route['view'], true>;

/** The views of the app's routes, every one. */
export const VIEWS = Object.keys(EVERY_VIEW) as readonly Route['view'][];

/** Which element a session needs: a join link names it, since a join of the wrong kind fails. */
export type SessionKind = 'terminal' | 'desktop';

/** A workspace's routes: a target's session, or a joined one. */
export type WorkspaceRoute = Extract<Route, { readonly view: 'session' | 'join' }>;

/** Whether `route` is one of the workspace's. */
export function isWorkspace(route: Route): route is WorkspaceRoute {
  return route.view === 'session' || route.view === 'join';
}

/** The views of the admin's routes. */
const ADMIN_VIEWS: readonly string[] = [
  'admin-targets',
  'admin-new',
  'admin-target',
  'admin-keys',
  'admin-users',
  'admin-user',
  'admin-roles',
  'admin-agents',
  'admin-agent-new',
  'admin-policy',
  'admin-clients',
  'admin-providers',
  'admin-tokens',
  'admin-settings',
  'admin-nodes',
  'admin-operations',
] satisfies Route['view'][];

/** The views of the people's routes: Users, a user and Roles. */
const PEOPLE_VIEWS: readonly string[] = ['admin-users', 'admin-user', 'admin-roles'] satisfies Route['view'][];

/** Whether `route` is one of the people's (the banner's Users), else Connections'. */
export function isPeople(route: Route): boolean {
  return PEOPLE_VIEWS.includes(route.view);
}

/** The views of the agents' routes (Agents' access): service principals, a new one, and the policy;
 * and agents' access for admins': hosted clients, every person's connector tokens, and the
 * settings. */
const AGENTS_VIEWS: readonly string[] = ['admin-agents', 'admin-agent-new', 'admin-policy', 'admin-clients', 'admin-providers', 'admin-tokens', 'admin-settings'] satisfies Route['view'][];

/** Whether `route` is one of the agents' (the banner's Agents). */
export function isAgents(route: Route): boolean {
  return AGENTS_VIEWS.includes(route.view);
}

/** The admin's routes: they need an admin. */
export type AdminRoute = Extract<Route, { readonly view: `admin-${string}` }>;

/** Whether `route` is one of the admin's. */
export function isAdmin(route: Route): route is AdminRoute {
  return ADMIN_VIEWS.includes(route.view);
}

/** The recordings' routes: Recordings and a recording. */
export type RecordingsRoute = Extract<Route, { readonly view: 'recordings' | 'recording' }>;

/** Whether `route` is one of the recordings' (the banner's Recordings). */
export function isRecordings(route: Route): route is RecordingsRoute {
  return route.view === 'recordings' || route.view === 'recording';
}

/** The oversight's routes (Live sessions and the audit log): the live sessions and the audit log, an admin's or an
 * auditor's. */
export type OversightRoute = Extract<Route, { readonly view: 'live' | 'audit' }>;

/** Whether `route` is one of the oversight's. */
export function isOversight(route: Route): route is OversightRoute {
  return route.view === 'live' || route.view === 'audit';
}

/** A path segment decoded, or null if it isn't a valid encoding or is empty. */
function segment(text: string): string | null {
  try {
    const name = decodeURIComponent(text);
    return name === '' ? null : name;
  } catch {
    return null;
  }
}

/** A list's `folder` from the URL's query: none when it is absent or empty. */
function folderOf(query: URLSearchParams): { readonly folder?: string } {
  const folder = query.get('folder') ?? '';
  return folder === '' ? {} : { folder };
}

/** The run the URL's query names, if it names one. */
function runOf(query: URLSearchParams): { readonly run?: string } {
  const run = query.get('run') ?? '';
  return /^ru-[0-9a-f]{24}$/.test(run) ? { run } : {};
}

/** A list's query (home's, Connections'): its folder, then its search; `''` for neither. */
function listQuery(route: { readonly q: string; readonly folder?: string }): string {
  const query = new URLSearchParams();
  if (route.folder !== undefined && route.folder !== '') query.set('folder', route.folder);
  if (route.q !== '') query.set('q', route.q);
  const text = query.toString();
  return text === '' ? '' : `?${text}`;
}

/** Where the app lives. */
export const BASE = '/app/';

/** The views whose route is their view alone: each one's path under /app/, and the catalogue's
 * word for its title. One table for `match`, `href` and `titleOf`, rather than a case of each. */
const PLAIN = {
  gallery: ['gallery', 'gallery.title'],
  // The first-run code is in the fragment, which never reaches a route.
  'first-run': ['setup', 'first-run.title'],
  // An invitation's link: its code is in the fragment too.
  invite: ['invite', 'invite.title'],
  preferences: ['preferences', 'prefs.title'],
  // A person's own agents' access: their apps, tokens and kill switch.
  mine: ['me/agents', 'mine.title'],
  // A person's agents' confirmations and live sessions.
  inbox: ['inbox', 'inbox.title'],
  // A person's runs, on every target, those that need them first.
  runs: ['runs', 'runs.title'],
  // A person's skills: the tasks they taught Salsa in writing.
  skills: ['skills', 'skills.title'],
  'admin-roles': ['admin/roles', 'roles.title'],
  // Agents' access: agents' access, an admin's.
  'admin-agents': ['admin/agents', 'agents.title'],
  'admin-agent-new': ['admin/agents/new', 'agents.new.title'],
  'admin-policy': ['admin/policy', 'policy.title'],
  // Agents' access for admins: hosted clients, every person's connector tokens, the settings.
  'admin-clients': ['admin/clients', 'clients.title'],
  'admin-providers': ['admin/providers', 'providers.title'],
  'admin-tokens': ['admin/connector-tokens', 'tokens.title'],
  'admin-settings': ['admin/settings', 'settings.title'],
  // The instance's nodes, and a node drained for an upgrade.
  'admin-nodes': ['admin/nodes', 'nodes.title'],
  // What needs an admin: confirmations waiting, the certificate, the outage model.
  'admin-operations': ['admin/operations', 'ops.title'],
  // The live sessions.
  live: ['live', 'live.title'],
} as const satisfies { readonly [V in Route['view'] as { readonly view: V } extends Extract<Route, { readonly view: V }> ? V : never]?: readonly [string, MessageKey] };

/** A view whose route is the view alone. */
type PlainView = keyof typeof PLAIN;
/** Each plain view by its path. */
const PLAIN_PATHS: ReadonlyMap<string, PlainView> = new Map(Object.entries(PLAIN).map(([view, [path]]) => [path, view as PlainView]));

/** The route `pathname` and `search` name: anything under /app/ that isn't one is not found. */
export function match(pathname: string, search = ''): Route {
  const query = new URLSearchParams(search);
  if (!pathname.startsWith(BASE)) return { view: 'not-found' };
  const rest = pathname.slice(BASE.length);
  if (rest === '') return { view: 'home', q: query.get('q') ?? '', ...folderOf(query) };
  const plain = PLAIN_PATHS.get(rest);
  if (plain !== undefined) return { view: plain };
  if (rest === 'sign-in') {
    const back = query.get('return_to');
    return {
      view: 'sign-in',
      returnTo: back !== null && returnTo(back) !== null ? back : null,
      loginError: query.get('login_error'),
    };
  }
  // A confirmation: the link a held MCP call gives the person.
  const confirmation = /^confirmations\/([^/]+)$/.exec(rest);
  const approval = confirmation?.[1] === undefined ? null : segment(confirmation[1]);
  if (approval !== null) return { view: 'confirm', id: approval };
  // A hosted MCP client's authorization request, where
  // `/oauth/authorize` sends the browser.
  const consent = /^consent\/([^/]+)$/.exec(rest);
  const request = consent?.[1] === undefined ? null : segment(consent[1]);
  if (request !== null) return { view: 'consent', id: request };
  const joined = /^sessions\/([^/]+)$/.exec(rest);
  const id = joined?.[1] === undefined ? null : segment(joined[1]);
  if (id !== null) {
    const kind = query.get('kind');
    if (kind !== 'terminal' && kind !== 'desktop') return { view: 'not-found' };
    // Invisible monitoring: an admin's unlisted watch, which the launch refuses to anyone else.
    return query.get('unlisted') === '1' ? { view: 'join', session: id, kind, unlisted: true } : { view: 'join', session: id, kind };
  }
  if (rest === 'admin/targets') return { view: 'admin-targets', q: query.get('q') ?? '', ...folderOf(query) };
  // `new` is the new target's form; a target named `new` is `%6Eew` (href's), which isn't.
  if (rest === 'admin/targets/new') return { view: 'admin-new', from: query.get('from') || null };
  const edit = /^admin\/targets\/([^/]+)$/.exec(rest);
  const editName = edit?.[1] === undefined ? null : segment(edit[1]);
  if (editName !== null) return { view: 'admin-target', name: editName };
  // The enrolment keys, beside Connections.
  if (rest === 'admin/enrolment-keys') return { view: 'admin-keys' };
  if (rest === 'admin/users') return { view: 'admin-users', q: query.get('q') ?? '' };
  const user = /^admin\/users\/(u-[0-9a-f]{24})$/.exec(rest);
  if (user?.[1] !== undefined) return { view: 'admin-user', id: user[1] };
  // Recordings, its filters the URL's query, and a recording by its id.
  if (rest === 'recordings') return { view: 'recordings', filter: filterOf(query) };
  const recording = /^recordings\/(s-[0-9a-f]{24})$/.exec(rest);
  if (recording?.[1] !== undefined) {
    const at = Number(query.get('at'));
    return { view: 'recording', id: recording[1], ...runOf(query), ...(at > 0 && { at }) };
  }
  // The audit log, its filters the URL's query.
  if (rest === 'audit') return { view: 'audit', filter: auditFilterOf(query) };
  const target = /^targets\/([^/]+)$/.exec(rest);
  const name = target?.[1] === undefined ? null : segment(target[1]);
  if (name !== null) {
    if (query.get('focus') !== 'agent') return { view: 'session', target: name };
    return { view: 'session', target: name, focus: 'agent', ...runOf(query) };
  }
  return { view: 'not-found' };
}

/** The sections whose own address has no page (/app/targets, /app/admin), each the path under /app/
 * of the page its navigation's item opens: sessions are started from the targets, a confirmation is
 * the Inbox's, and a consent page is Your agents'. The admin's is an admin's alone (the shell's). */
const SECTIONS: ReadonlyMap<string, string> = new Map([
  ['targets', ''],
  ['sessions', ''],
  ['confirmations', 'inbox'],
  ['consent', 'me/agents'],
  ['me', 'me/agents'],
  ['admin', 'admin/targets'],
]);

/** The page's path a section's own address goes to (with its last `/` or without), else null. */
export function sectionOf(pathname: string): string | null {
  const to = pathname.startsWith(BASE) ? SECTIONS.get(pathname.slice(BASE.length).replace(/\/$/, '')) : undefined;
  return to === undefined ? null : BASE + to;
}

/** The URL (path and query) of `route`. */
export function href(route: Route): string {
  switch (route.view) {
    case 'home':
      return `${BASE}${listQuery(route)}`;
    case 'sign-in': {
      const query = new URLSearchParams();
      if (route.returnTo !== null) query.set('return_to', route.returnTo);
      if (route.loginError !== null) query.set('login_error', route.loginError);
      const text = query.toString();
      return `${BASE}sign-in${text === '' ? '' : `?${text}`}`;
    }
    case 'session':
      // A run's id is `ru-` and hex (as `match` takes it): nothing to encode.
      return `${BASE}targets/${encodeURIComponent(route.target)}${route.focus === 'agent' ? `?focus=agent${route.run === undefined ? '' : `&run=${route.run}`}` : ''}`;
    case 'join':
      return `${BASE}sessions/${encodeURIComponent(route.session)}?${new URLSearchParams({ kind: route.kind, ...(route.unlisted === true && { unlisted: '1' }) })}`;
    case 'consent':
      return `${BASE}consent/${encodeURIComponent(route.id)}`;
    case 'confirm':
      return `${BASE}confirmations/${encodeURIComponent(route.id)}`;
    case 'admin-targets':
      return `${BASE}admin/targets${listQuery(route)}`;
    case 'admin-new':
      return route.from === null ? `${BASE}admin/targets/new` : `${BASE}admin/targets/new?${new URLSearchParams({ from: route.from })}`;
    case 'admin-target':
      return `${BASE}admin/targets/${route.name === 'new' ? '%6Eew' : encodeURIComponent(route.name)}`;
    case 'admin-keys':
      return `${BASE}admin/enrolment-keys`;
    case 'admin-users':
      return route.q === '' ? `${BASE}admin/users` : `${BASE}admin/users?${new URLSearchParams({ q: route.q })}`;
    case 'admin-user':
      return `${BASE}admin/users/${encodeURIComponent(route.id)}`;
    case 'recordings': {
      const query = filterQuery(route.filter);
      return query === '' ? `${BASE}recordings` : `${BASE}recordings?${query}`;
    }
    case 'recording':
      return `${BASE}recordings/${encodeURIComponent(route.id)}${route.run === undefined ? '' : `?run=${route.run}${route.at === undefined ? '' : `&at=${route.at}`}`}`;
    case 'audit': {
      const query = auditFilterQuery(route.filter);
      return query === '' ? `${BASE}audit` : `${BASE}audit?${query}`;
    }
    case 'not-found':
      return BASE;
    default:
      return `${BASE}${PLAIN[route.view][0]}`;
  }
}

/** Whether the route's view needs a signed-in user: signed out, it goes to sign-in instead. */
export function needsUser(route: Route): boolean {
  return route.view === 'home' || isWorkspace(route) || route.view === 'preferences' || route.view === 'mine' || route.view === 'consent' || route.view === 'inbox' || route.view === 'runs' || route.view === 'skills' || route.view === 'confirm' || isAdmin(route) || isRecordings(route) || isOversight(route);
}

/** The catalogue's word for the route's title (`document.title` is `{page} · Salsa`), or the
 * target's name for a session. */
export function titleOf(route: Route): { readonly key: MessageKey; readonly params?: Readonly<Record<string, string>> } | { readonly text: string } {
  switch (route.view) {
    case 'home':
      return { key: 'home.title' };
    case 'sign-in':
      return { key: 'sign-in.title' };
    case 'session':
      return { text: route.target };
    case 'join':
      return { key: 'workspace.join.title', params: { id: route.session } };
    case 'consent':
      return { key: 'consent.title' };
    case 'confirm':
      return { key: 'confirm.title' };
    case 'admin-targets':
      return { key: 'admin.title' };
    case 'admin-new':
      return { key: 'admin.new.title' };
    case 'admin-target':
      return { text: route.name };
    case 'admin-keys':
      return { key: 'keys.title' };
    case 'admin-users':
      return { key: 'users.title' };
    case 'admin-user':
      return { key: 'users.user.title', params: { id: route.id } };
    case 'recordings':
      return { key: 'recordings.title' };
    case 'recording':
      return { key: 'recording.title', params: { id: route.id } };
    case 'audit':
      return { key: 'audit.title' };
    case 'not-found':
      return { key: 'state.not-found.title' };
    default:
      return { key: PLAIN[route.view][1] };
  }
}

/** The longest `return_to`, in bytes, as the server has it. */
export const MAX_RETURN_TO = 1024;

/**
 * `path` if it is a `return_to` the server takes, else null: 1–1,024 bytes of
 * 0x21–0x7E but `\`; `/app/` or under it; no `//`, no `#`, and no `.` or `..` path segment (nor
 * one a browser reads as such, `%2e`). The sign-in link is built from it.
 */
export function returnTo(path: string): string | null {
  if (path.length === 0 || path.length > MAX_RETURN_TO) return null;
  for (let k = 0; k < path.length; k += 1) {
    const c = path.charCodeAt(k);
    if (c < 0x21 || c > 0x7e || c === 0x5c) return null;
  }
  if (!path.startsWith(BASE) || path.includes('//') || path.includes('#')) return null;
  const route = path.split('?', 1)[0] ?? '';
  // No encoded / or \ before the query: no decoding on the way back can make // or a \ of it.
  if (/%(2f|5c)/i.test(route)) return null;
  for (const segment of route.split('/')) {
    const dots = segment.toLowerCase().replaceAll('%2e', '.');
    if (dots === '.' || dots === '..') return null;
  }
  return path;
}

/** The sign-in view's URL for coming back to `from` (a path and query under /app/), or plain
 * sign-in when it isn't a valid `return_to`. */
export function signInFor(from: string): string {
  return href({ view: 'sign-in', returnTo: returnTo(from), loginError: null });
}

/** The steps of `run`: in the agent panel beside its target (or `target`, another of its own); once
 * it ended, beside the recording of its last session there (at the moment `at`, RFC 3339), so that
 * reading what it did opens no session. */
export function stepsHref(run: StepsRun, target: string = run.target, at?: string): string {
  const id = run.ended_at == null ? undefined : run.sessions?.filter((s) => s.target === target && s.recording !== '').at(-1)?.recording;
  return href(id === undefined ? { view: 'session', target, focus: 'agent', run: run.id } : { view: 'recording', id, run: run.id, ...(at !== undefined && { at: Date.parse(at) }) });
}

/** What `stepsHref` reads of a run. */
interface StepsRun {
  readonly id: string;
  readonly target: string;
  readonly ended_at?: string | null;
  readonly sessions?: readonly { readonly target: string; readonly recording: string }[];
}
