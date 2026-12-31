// The shell: the banner (Salsa's mark, the navigation and the
// user's menu), `main` with the route's view, the title, and the focus on navigation. It
// loads the current user; a view that needs one, signed out, goes to sign-in with its way back.
//
// The banner is a side navigation (views/nav.tsx), beside `main`: the places in two
// groups, the person's work and Administration, whole or collapsed to its icons (in a session
// collapsed unless the person expands it there), and a bar with a menu button under a phone's
// width. A skip link before it goes to the view's heading. A page with no user yet (anyone signed
// out; sign-in, first run and an invitation until someone is known to be signed in) has the mark
// alone; and sign-in, first run and an invitation, then, not even that: their welcome card has it.
// What the paragraphs below say of "the banner" is that navigation.
//
// An admin (`me.admin`) has Connections in the banner; the admin's views are a chunk of
// their own, imported when one is first shown, and someone who isn't an admin sees the forbidden
// state there instead.
//
// The shell holds the workspace's tabs (workspace/model.ts), so that sessions outlive
// navigation. The workspace's view is loaded with the elements the first time a
// session route shows, and stays mounted while any tab is open, hidden behind other routes. The
// banner has Sessions (N), and the user's menu Preferences; the preferences (preferences.ts) are
// read once after `me`.
//
// The first-run view (`/app/setup`) needs nobody, and a signed-in person there goes home;
// an invitation's link (`/app/invite`) needs nobody either;
// an admin has Users in the banner too, for the people's views (Users, a user, Roles), which load
// with the admin's chunk. A user's heading is their name once their page has read it.
//
// Everyone signed in has Recordings in the banner, after Sessions; Recordings and a
// recording are in the person's views' chunk (person-views.ts), and a recording's heading is its
// target and start once its page has read them.
//
// An admin and an auditor (`me.auditor`) have Live sessions and Audit log in the banner,
// after Recordings; both load with the admin's chunk (admin/views.tsx), and anyone else sees the
// forbidden state there.
//
// A person's own agents' access: in login mode the user's menu has Your
// agents, after Preferences (`--dev`'s browser, no person, has none, and the view says so): their
// connected apps and connector tokens, each killed, lifted and revoked there (mine/views.tsx). The
// consent page (`/app/consent/ID`, where `/oauth/authorize` sends a hosted MCP client's
// authorization request) is mine/consent.tsx. Both are in the person's views' chunk.
//
// Agents' access: an admin has Agents in the banner too, after Users, for the agents' views (service
// principals, a new one, and the policy), which load with the admin's chunk.
//
// A person's agents' confirmations and live sessions: everyone signed
// in has Inbox in the banner, after Recordings, with a badge that counts the confirmations waiting
// for them and their agents' pending requests for a person, read by one
// poller while they are signed in (confirms/waiting.ts), wherever they are in the app; the link's
// name says each count in words, and the tab's title starts with the badge's count, `(N) `, so that
// it shows from another tab. The badge's box always has the same size, shown or not, so the banner
// (and a session below it) never moves when a confirmation comes or goes. The inbox and one
// confirmation (the link a held MCP call gives) are confirms/views.tsx, in the person's views' chunk.
//
// A person's runs: everyone signed in has Runs in the banner, after Inbox, with a
// badge of its own (as Inbox's) that counts the runs that need them, read by the same poller; its
// name says it in words. The title's count is everything that waits for the person, each once: the
// confirmations, the requests, and the runs paused or held by them, which neither of those counts.
// The runs view (runs/views.tsx) is in the person's views' chunk.

import type { UserPreferences } from '@salsa/api';
import type { ComponentChildren } from 'preact';
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';

import { apiUnasked, messageOf, onSignedOut, signedOut as isSignedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Icon } from '../ds/icon.tsx';
import { Toasts } from '../ds/toast.tsx';
import { plus } from '../ds/icons.ts';
import { want } from '../intent.ts';
import { forgetKept, nowSignedIn, nowSignedOut, startKeeping } from '../kept.ts';
import { t } from '../messages/index.ts';
import { afterFirstPicture } from '../first-picture.ts';
import { current, type FocusTarget, go, interceptLinks, onNavigate } from '../navigate.ts';
import { DEFAULTS, Prefs } from '../preferences.ts';
import { announceSignedIn, setSignedIn, watchSignIn } from '../signed-in.ts';
import { type AdminRoute, BASE, type OversightRoute, type RecordingsRoute, type Route, href, isAdmin, isWorkspace, match, needsUser, sectionOf, signInFor, titleOf } from '../routes.ts';
import { type Counts, NO_COUNTS, appTitle, onWaiting, risen, sameCounts, start as startWaiting, stop as stopWaiting, waitingCount } from '../confirms/waiting.ts';
import { announceNeeds } from '../read-aloud.ts';
import { listening, onListening } from '../talking.ts';
import { askAgentFocus, forgetAgentFocus } from '../workspace/agent-focus.ts';
import { close as closeTab, EMPTY, hrefOf, type Joined, joinedOf, keyOf, open as openTab, selectedTab, withJoined, type Workspace } from '../workspace/model.ts';
import { type Refusal, onLeft, onSaid, sayLeft, sayRefused } from '../runs/draft.ts';
import { newTask } from '../runs/new-task.ts';
import { ask as askAdmin, askOnClick } from '../admin/ask.ts';
import { useProviderKnown } from '../agents/provider-known.ts';
import { adminViews, Chunk, lazy, personViews, sessionClient, useLazy } from './chunk.tsx';
import { Heading } from './heading.ts';
import { HomeView, targetPicker } from './home.tsx';
import { SideNav, useNav } from './nav.tsx';
import { SignInView } from './sign-in.tsx';
import { ErrorState, Forbidden, Loading, NotFound, Page, Welcome } from './states.tsx';
import { StepUpDialog } from './step-up.tsx';
import { User, isJsonSignIn, type UserState } from './user.ts';

/** The route and the workspace's tabs, changed together at each navigation, so that a session
 * route's tab is selected in the same render that shows it. */
interface Place {
  readonly route: Route;
  readonly ws: Workspace;
  /** A target the full workspace couldn't open, while its route shows. */
  readonly full: string | null;
  /** The tab key whose target `target_get` didn't find, while its route shows. */
  readonly missing: string | null;
  /** Where the navigation to this route puts the focus. */
  readonly focus: FocusTarget;
}

function arrive(place: Place, route: Route, focus: FocusTarget): Place {
  if (!isWorkspace(route)) return { ...place, route, full: null, missing: null, focus };
  const opened = openTab(place.ws, route);
  const name = route.view === 'session' ? route.target : route.session;
  return { route, ws: opened.ws, full: opened.result === 'full' ? name : null, missing: null, focus };
}

/** What the shell renders a route as: not found's href is home's, so the view itself is part of it. */
function routeKey(route: Route): string {
  return `${route.view} ${href(route)}`;
}

// The workspace, in the person's views' chunk (person-views.ts), and what it uses of the session's
// client, in the client's: both load at once, and the workspace draws once both are there.
const workspaceModule = lazy(() => Promise.all([personViews.get(), sessionClient.get()]).then(([views]) => views));

/** Runs `work` once the page is idle (Safari has no `requestIdleCallback`: a second on); returns
 * what cancels it. */
function whenIdle(work: () => void): () => void {
  if (typeof requestIdleCallback === 'function') {
    const id = requestIdleCallback(work, { timeout: 2000 });
    return () => cancelIdleCallback(id);
  }
  const timer = setTimeout(work, 1000);
  return () => clearTimeout(timer);
}

/** Once `me` is read: a browser that holds a push subscription keeps it
 * only if the server lists it as this person's (notify.ts's `endOthers`, in the person's views'
 * chunk). A session can end without a sign-out, and the next person here isn't sent the last one's
 * runs' news. A browser with none asks nothing, and loads nothing. */
function endOthersNotifications(): void {
  if (!window.isSecureContext || !('serviceWorker' in navigator)) return;
  navigator.serviceWorker
    .getRegistration('/app/')
    .then((reg) => reg?.pushManager?.getSubscription())
    .then((sub) => sub && personViews.get().then((views) => views.endOthers()))
    .catch(() => {});
}

export function App() {
  // Before anything is read or drawn: what the last document wrote as it went to the sign-in.
  useState(() => startKeeping());
  const [place, setPlace] = useState<Place>(() => arrive({ route: current(), ws: EMPTY, full: null, missing: null, focus: 'heading' }, current(), 'heading'));
  const { route, ws } = place;
  const [user, setUserState] = useState<UserState>({ state: 'loading' });
  // The user's state as it is now, not as the last frame drew it: what a tab's message or the tab
  // shown again does depends on it (watchSignIn), and may come before the next frame.
  const userNow = useRef<UserState>(user);
  const setUser = useCallback((next: UserState) => {
    userNow.current = next;
    // Before the views are drawn for it: what was typed is held, or given back to its person.
    if (next.state === 'ready') nowSignedIn(next.me.id);
    else if (next.state === 'signed-out') nowSignedOut();
    setUserState(next);
  }, []);
  // Who this page was last signed in as (null: not yet): a page that was signed in and finds itself
  // signed out keeps its sessions, paused.
  const signedInAs = useRef<string | null>(null);
  const [prefs, setPrefs] = useState<UserPreferences | null>(null);
  const [prefsRead, setPrefsRead] = useState(false);

  // The route the last navigation went to, as it went: an effect for an earlier one moves no focus.
  // Heard from the first commit's layout effects on, so a section's own address replaced there
  // (below) is drawn as its page.
  const latest = useRef(routeKey(place.route));
  useLayoutEffect(
    () =>
      onNavigate((focus) => {
        const route = current();
        latest.current = routeKey(route);
        setPlace((p) => arrive(p, route, focus));
      }),
    [],
  );
  useEffect(() => interceptLinks(), []);

  // The last read of `me` asked: an earlier one's answer, come later, is out of date.
  const asked = useRef(0);
  const reload = useCallback(() => {
    // Loading already (the first read), the shell isn't drawn again for it; nor is it when signed
    // out, which stays until the answer (the sessions a sign-out elsewhere paused stay, below).
    const was = userNow.current.state;
    if (was !== 'loading' && was !== 'signed-out') setUser({ state: 'loading' });
    const n = ++asked.current;
    // The preferences, beside `me`, not once it has answered: a session's page waits for both
    // before its session starts, and each is a round trip. Until they load, or if the read
    // fails, the defaults; signed out, both reads say so.
    apiUnasked.preferencesGet().then(
      (answer) => {
        setPrefs(answer);
        setPrefsRead(true);
      },
      (e: unknown) => {
        setPrefsRead(true);
        if (isSignedOut(e)) setUser({ state: 'signed-out' });
      },
    );
    apiUnasked.me().then(
      (me) => {
        if (n !== asked.current) return;
        setUser({ state: 'ready', me });
        endOthersNotifications();
      },
      (e: unknown) => {
        if (n !== asked.current) return;
        // A paused page's look that fails (the server restarting) stays paused, its sessions kept,
        // and looks again at the next sign-in heard of: an error in their place would end them.
        const paused = was === 'signed-out' && signedInAs.current !== null;
        setUser(isSignedOut(e) || paused ? { state: 'signed-out' } : { state: 'error', message: messageOf(e) });
      },
    );
  }, [setUser]);
  // `me` is asked as the shell is placed, not after its first frame.
  useLayoutEffect(reload, [reload]);
  const signedOut = useCallback(() => setUser({ state: 'signed-out' }), [setUser]);
  useLayoutEffect(() => onSignedOut(signedOut), [signedOut]);
  // Signing out here (the user menu, the palette) closes every session tab first, which ends its
  // session; found signed out by a call (another tab's sign-out, the sign-in's expiry), the tabs
  // stay (below).
  const signOutHere = useCallback(() => {
    setPlace((p) => ({ ...p, ws: EMPTY }));
    forgetKept();
    signedOut();
  }, [signedOut]);
  const context = useMemo(() => ({ user, reload, signedOut }), [user, reload, signedOut]);
  // The sessions' resumes wait for the browser's next
  // sign-in (signed-in.ts). Found signed in, this tab tells the others; while signed out, it looks
  // again when another tab says so, or when it is shown again (only then: watchSignIn). Someone
  // else signed in here since: the last person's tabs, kept while signed out, close, and a
  // session's route goes home.
  useEffect(() => watchSignIn(() => userNow.current.state === 'signed-out', reload), [reload]);
  const me = user.state === 'ready' ? user.me.id : null;
  useEffect(() => {
    if (me !== null) {
      if (signedInAs.current !== null && signedInAs.current !== me) {
        setPlace((p) => ({ ...p, ws: EMPTY }));
        if (isWorkspace(current())) go(BASE, { replace: true });
      }
      signedInAs.current = me;
      setSignedIn(true);
      announceSignedIn();
    } else if (user.state === 'signed-out') {
      setSignedIn(false);
    }
  }, [user.state, me]);
  const prefsContext = useMemo(() => ({ preferences: prefs?.preferences ?? DEFAULTS, loaded: setPrefs, read: prefsRead }), [prefs, prefsRead]);

  // What waits for the person, read while they are signed in.
  const [counts, setCounts] = useState(NO_COUNTS);
  // A count that rises after the first read is said once, in words (the navigation's live
  // region); one that falls, or the first read's, says nothing. Signed out, the reading stops
  // (`loading`) and what was said goes with it: the next person signed in here starts with nothing.
  const [said, setSaid] = useState('');
  const read = useRef<Counts | null>(null);
  useEffect(
    () =>
      onWaiting((w) => {
        const next = waitingCount(w);
        setCounts((now) => (sameCounts(now, next) ? now : next));
        if (w.state === 'loading') {
          read.current = null;
          setSaid('');
        }
        if (w.state !== 'ready') return;
        if (read.current !== null && !sameCounts(read.current, next)) setSaid(risen(read.current, next));
        read.current = next;
      }),
    [],
  );
  // Started in the render that has `me`, not a frame later.
  // A sign-in by Guacamole's encrypted JSON has nothing waiting for it.
  const json = isJsonSignIn(user);
  useLayoutEffect(() => {
    if (user.state === 'ready' && !json) startWaiting();
    else stopWaiting();
  }, [user.state, json]);
  useEffect(() => () => stopWaiting(), []);
  // Read aloud says each run that comes to need the person, wherever they are in the app.
  useEffect(() => {
    const off = announceNeeds();
    return () => void off();
  }, []);

  // Signed out, every tab closes; a view that needs a user replaces itself with sign-in, which
  // comes back to it; signed in, sign-in goes on. A page that was signed in and finds itself
  // signed out keeps its tabs, and a session's route: each session says so, and goes on where it
  // was once the browser is signed in again.
  useEffect(() => {
    const keep = signedInAs.current !== null;
    if (user.state === 'signed-out') {
      if (!keep) setPlace((p) => ({ ...p, ws: EMPTY }));
      setPrefs(null);
    }
    if (user.state === 'signed-out' && needsUser(route) && !(keep && isWorkspace(route))) {
      go(signInFor(location.pathname + location.search), { replace: true });
    } else if (user.state === 'ready' && route.view === 'sign-in') {
      go(route.returnTo ?? BASE, { replace: true });
    }
  }, [user, route]);
  // A section's own address (/app/targets, /app/admin) goes where its navigation's item does, the
  // address bar too, before a paint (sectionOf). An admin's page waits for `me` (not found shows
  // loading until it is read), and is no one else's: theirs stays not found. Signed out, it goes on
  // to the sign-in, which comes back to it.
  useLayoutEffect(() => {
    const to = route.view === 'not-found' ? sectionOf(location.pathname) : null;
    if (to !== null && (!isAdmin(match(to)) || user.state === 'signed-out' || (user.state === 'ready' && user.me.admin))) go(to, { replace: true });
  }, [user, route]);

  const key = routeKey(route);
  const named = titleOf(route);
  // A joined session is named by what it is, once its tab has read that.
  const joined = joinedOf(ws, route);
  const page = joined !== null ? t('workspace.join.named', joined) : 'key' in named ? t(named.key, named.params) : named.text;
  // The title, with the count of what waits before it while anything does (as the badge says it), set
  // in the same commit as the badge.
  // While an agent panel listens (Talk), the title says so first.
  const [listens, setListens] = useState(listening);
  useEffect(() => onListening(setListens), []);
  useLayoutEffect(() => {
    const title = appTitle(page, counts);
    document.title = listens ? t('talk.title', { title }) : title;
  }, [key, page, counts, listens]);
  // The focus, as this route's navigation asked. An effect that waited past the next navigation (a
  // busy page runs input before timers, and Preact runs a waiting effect as it renders again) moves
  // nothing: the focus is the next route's.
  const focusTarget = place.focus;
  useEffect(() => {
    if (latest.current !== key) return;
    const target = focusTarget;
    // A request for an agent panel's focus that no tab took is the last route's only.
    forgetAgentFocus();
    if (target === 'keep') return;
    // Home's picker, focused, focuses its search.
    const search = target === 'search' ? targetPicker() : null;
    (search ?? document.querySelector<HTMLElement>('main h1'))?.focus();
    // A run's Reply or Steps: into the target's agent panel, which its tab shows (the tab may open
    // once the workspace's module has loaded, and claims the request then).
    if (search === null && route.view === 'session' && route.focus === 'agent') askAgentFocus(route.target, route.run ?? null);
    // A session route: into its element when its session is open (after the heading, which a
    // session not yet open keeps).
    else if (search === null && isWorkspace(route)) void workspaceModule.current?.then((module) => module.focusSelected());
  }, [key]);

  // The workspace's view, loaded the first time a session route shows.
  const [workspace, load] = useLazy(workspaceModule);
  const shown = isWorkspace(route);
  const layer = shown || ws.tabs.length > 0;
  useLayoutEffect(() => {
    if (layer && workspace === null) load();
  }, [layer]);
  // ...and before that, once the page is idle: the first
  // session opened from home then waits for none of its code, the client's included, nor for its
  // workers to start (`prepare`). A failure here is forgotten (`lazy`), and the open asks again.
  // A page that loaded on a session's own address is opening one already: it prepares for the
  // next a moment after that one has shown its first picture, so that the other kind's workers
  // and WebAssembly aren't fetched beside what this session needs (first-picture.ts).
  useEffect(() => {
    const prepare = () => void workspaceModule.get().then((module) => module.prepare(), () => {});
    return isWorkspace(route) ? afterFirstPicture(prepare) : whenIdle(prepare);
  }, []);

  // Selecting a tab from the list: the URL replaced, the focus kept on the tab.
  const onSelect = useCallback((tabKey: string) => {
    const tab = ws.tabs.find((each) => each.key === tabKey);
    if (tab !== undefined) go(hrefOf(tab), { replace: true, focus: 'keep' });
  }, [ws]);
  // Closing a tab: its neighbour's route, with the focus in its element; with none left, home with
  // the focus in the search.
  // Closing a tab that isn't the one shown, the route and the focus stay.
  const onClose = useCallback((tabKey: string) => {
    const tab = selectedTab(closeTab(ws, tabKey));
    setPlace((p) => ({ ...p, ws: closeTab(p.ws, tabKey) }));
    if (tab === null) go(BASE, { focus: 'search' });
    else if (!(isWorkspace(route) && keyOf(route) === tab.key)) go(hrefOf(tab), { replace: true });
  }, [ws, route]);
  const onNotFound = useCallback((tabKey: string) => {
    setPlace((p) => ({ ...p, ws: closeTab(p.ws, tabKey), missing: isWorkspace(p.route) && keyOf(p.route) === tabKey ? tabKey : p.missing }));
  }, []);
  // A tab whose open or join found the browser signed out has no session to keep, as a paused one
  // has: it goes, and its route goes to sign-in, which comes back to it (the other tabs stay).
  const onRefused = useCallback((tabKey: string) => {
    setPlace((p) => ({ ...p, ws: closeTab(p.ws, tabKey) }));
    signedOut();
    const now = current();
    if (isWorkspace(now) && keyOf(now) === tabKey) go(signInFor(location.pathname + location.search), { replace: true });
  }, [signedOut]);

  const onJoined = useCallback((tabKey: string, session: Joined) => {
    setPlace((p) => ({ ...p, ws: withJoined(p.ws, tabKey, session) }));
  }, []);

  const selected = selectedTab(ws) ?? ws.tabs[0];
  const missing = shown && place.missing !== null && place.missing === keyOf(route);
  const heading = shown ? page : '';

  // The navigation: collapsed in a session unless the person expanded it there. A page with no
  // user yet has the mark alone: anyone signed out, and sign-in, first run and an invitation's
  // page until someone is known to be signed in (who then has the navigation there too: an admin
  // trying an invitation's link goes on to Users from it).
  const nav = useNav(shown ? 'session' : 'pages', key);
  const forNobody = route.view === 'sign-in' || route.view === 'first-run' || route.view === 'invite';
  const bare = user.state === 'signed-out' || (forNobody && user.state !== 'ready');
  // Sign-in, first run and an invitation, with no user: the welcome card alone, which has the mark.
  const welcome = bare && forNobody;
  // The skip link: to the view's heading, where a navigation puts the focus.
  const skip = useCallback((e: MouseEvent) => {
    e.preventDefault();
    document.querySelector<HTMLElement>('main h1')?.focus();
  }, []);

  return (
    <User.Provider value={context}>
      <Prefs.Provider value={prefsContext}>
        <div data-testid="app-shell" class="shell" data-layout={bare ? 'bare' : nav.layout} data-nav={bare || nav.layout === 'phone' ? undefined : nav.full ? 'full' : 'rail'} data-over={!bare && nav.over ? '' : undefined}>
          {!bare && (
            <a href="#app-main" class="shell-skip" data-testid="app-skip" onClick={skip}>
              {t('nav.skip')}
            </a>
          )}
          {!welcome && (
            <SideNav
              nav={nav}
              bare={bare}
              route={route}
              user={user}
              counts={counts}
              sessions={selected === undefined ? null : { href: hrefOf(selected), count: ws.tabs.length }}
              said={said}
              onSignedOut={signOutHere}
            />
          )}
          <main id="app-main" data-testid="app-main" class="shell-main">
            {!shown && <View route={route} sessions={ws.tabs} />}
            {layer && (
              // After the route's view, so that home's heading is the first `main h1` the focus finds.
              <div class="workspace-layer" hidden={!shown}>
                <WorkspaceLayer
                  shown={shown}
                  heading={heading}
                  inner={!missing && workspace !== null && !('error' in workspace)}
                  paused={user.state === 'signed-out' && signedInAs.current !== null}
                >
                  {missing && <NotFound text={t('session.not-found', { name: route.view === 'session' ? route.target : '' })} />}
                  {workspace === null ? (
                    <Loading />
                  ) : 'error' in workspace ? (
                    <ErrorState message={workspace.error} onRetry={load} />
                  ) : (
                    <workspace.module.WorkspaceView
                      ws={ws}
                      shown={shown && !missing}
                      heading={heading}
                      full={shown ? place.full : null}
                      onSelect={onSelect}
                      onClose={onClose}
                      onNotFound={onNotFound}
                      onRefused={onRefused}
                      onJoined={onJoined}
                    />
                  )}
                </WorkspaceLayer>
              </div>
            )}
            {user.state === 'ready' && <Refused />}
          </main>
        </div>
        {user.state === 'ready' && <StepUpDialog />}
      </Prefs.Provider>
    </User.Provider>
  );
}

/** Goes back to the task that wasn't started: the form here, else Runs'. */
function backToTask(): void {
  const task = document.getElementById('app-runs-new-task');
  if (task !== null) {
    task.focus();
    return;
  }
  go(href({ view: 'runs' }));
  want('new-task');
}

const refused = (why: string) => ({ text: t('runs.refused.text', { why }), action: { text: t('runs.refused.back'), run: backToTask } });
/** It may have started: Runs says so before the form is of use. */
const unsure = (why: string) => ({ text: why, action: { text: t('runs.unsure.look'), run: () => go(href({ view: 'runs' })) } });

/** A task the server refused once its form was gone or out of the window (runs/draft.ts): said over
 * whatever page the person went on to, until they go back to it or dismiss it. */
function Refused() {
  const [said, setSaid] = useState<Refusal | null>(null);
  const [left, setLeft] = useState(false);
  useEffect(() => onSaid(setSaid), []);
  useEffect(() => onLeft(setLeft), []);
  return (
    <div class="shell-refused">
      <Toasts
        label={t('runs.refused')}
        toasts={[
          ...(left ? [{ id: 1, kind: 'refused' as const, ...unsure(t('runs.unsure.left')) }] : []),
          ...(said === null ? [] : [{ id: 0, kind: 'refused' as const, ...(said.unsure ? unsure(said.why) : refused(said.why)) }]),
        ]}
        onDismiss={(id) => (id === 0 ? sayRefused(null) : sayLeft(false))}
        toastTestId="app-refused"
        actionTestId="app-refused-back"
        dismissTestId="app-refused-dismiss"
      />
    </div>
  );
}

/** The pages a sign-in by Guacamole's encrypted JSON has: its connections,
 * listed and open, and the session its `join` watches. Any other is not found for it, as an
 * admin's page is for a person. */
const JSON_VIEWS: ReadonlySet<Route['view']> = new Set(['home', 'session', 'join', 'sign-in', 'not-found']);

function View({ route: asked, sessions }: { readonly route: Route; readonly sessions: Workspace['tabs'] }) {
  const { user } = useContext(User);
  const route: Route = isJsonSignIn(user) && !JSON_VIEWS.has(asked.view) ? { view: 'not-found' } : asked;
  switch (route.view) {
    case 'sign-in':
      return <SignInView loginError={route.loginError} returnTo={route.returnTo} />;
    case 'gallery':
      return (
        <Page testId="app-gallery" title={t('gallery.title')}>
          <Chunk chunk={adminViews} render={(m) => <m.GalleryView />} />
        </Page>
      );
    case 'first-run':
      return (
        <Welcome testId="app-first-run" title={t('first-run.title')}>
          <Chunk chunk={personViews} render={(m) => <m.FirstRunView />} />
        </Welcome>
      );
    case 'invite':
      return (
        <Welcome testId="app-invite" title={t('invite.title')}>
          <Chunk chunk={personViews} render={(m) => <m.InviteView />} />
        </Welcome>
      );
    case 'not-found':
      return (
        <Page testId="app-not-found-view" title={t('state.not-found.title')}>
          {user.state === 'loading' ? <Loading /> : <NotFound text={t('state.not-found.text')} />}
        </Page>
      );
    case 'home':
      return (
        <Gate testId="app-home" title={t('home.title')}>
          <HomeView q={route.q} folder={route.folder ?? ''} sessions={sessions} key="home" />
        </Gate>
      );
    case 'session':
    case 'join':
      // The workspace's layer shows these.
      return null;
    case 'preferences':
      return (
        <Gate testId="app-preferences" title={t('prefs.title')}>
          <Chunk chunk={personViews} render={(m) => <m.PreferencesView />} />
        </Gate>
      );
    case 'mine':
      return (
        <Gate testId="app-mine" title={t('mine.title')}>
          <MineGate />
        </Gate>
      );
    case 'consent':
      return (
        <Gate testId="app-consent" title={t('consent.title')}>
          <ConsentGate id={route.id} key={route.id} />
        </Gate>
      );
    case 'inbox':
      return (
        <Gate testId="app-inbox" title={t('inbox.title')}>
          <Chunk chunk={personViews} render={(m) => <m.InboxView />} />
        </Gate>
      );
    case 'confirm':
      return (
        <Gate testId="app-confirmation" title={t('confirm.title')}>
          <Chunk chunk={personViews} render={(m) => <m.ConfirmView id={route.id} key={route.id} />} />
        </Gate>
      );
    case 'runs':
      return (
        <Gate
          testId="app-runs"
          title={t('runs.title')}
          action={
            // The form it leads to is over the lists, and its Start is the page's one main action.
            <Button icon={plus} testId="app-runs-new-open" onClick={newTask}>
              {t('runs.new.open')}
            </Button>
          }
        >
          <Chunk chunk={personViews} render={(m) => <m.RunsView />} />
        </Gate>
      );
    case 'skills':
      return (
        <Gate
          testId="app-skills"
          title={t('skills.title')}
          text={t('skills.text')}
          action={
            <Button variant="primary" icon={plus} testId="app-skills-add" onClick={() => askAdmin('skill')}>
              {t('skills.add')}
            </Button>
          }
        >
          <Chunk chunk={personViews} render={(m) => <m.SkillsView />} />
        </Gate>
      );
    case 'admin-user':
      return <AdminUserPage route={route} key={route.id} />;
    case 'recordings':
      // Whose recordings the page lists is its header's line, there from the first
      // paint, so that the heading stays the same element while the user loads.
      return (
        <Gate testId="app-recordings" title={t('recordings.title')} text={recordingsScope(user)} textTestId="app-recordings-scope">
          <RecordingsGate route={route} key={href(route)} />
        </Gate>
      );
    case 'recording':
      return <RecordingPage route={route} key={route.run ?? route.id} />;
    case 'live':
      return (
        <Gate testId="app-live" title={t('live.title')} text={t('live.scope')}>
          <OversightGate route={route} />
        </Gate>
      );
    case 'audit':
      return (
        <Gate testId="app-audit" title={t('audit.title')} text={t('audit.scope')}>
          <OversightGate route={route} key={href(route)} />
        </Gate>
      );
    case 'admin-targets':
    case 'admin-new':
    case 'admin-target':
    case 'admin-keys':
    case 'admin-users':
    case 'admin-roles':
    case 'admin-agents':
    case 'admin-agent-new':
    case 'admin-policy':
    case 'admin-clients':
    case 'admin-providers':
    case 'admin-tokens':
    case 'admin-settings':
    case 'admin-nodes':
    case 'admin-operations': {
      const named = titleOf(route);
      const heading = 'key' in named ? t(named.key) : named.text;
      const header = adminHeader(route.view);
      return (
        <Gate testId={ADMIN_TEST_IDS[route.view]} title={heading} text={header.text} action={header.action && <AdminOnly>{header.action}</AdminOnly>}>
          <AdminGate route={route} />
        </Gate>
      );
    }
  }
}

/** An admin's page's line under its title and its main action,
 * for the pages of connections, people and agents. The actions that
 * open a dialog ask the chunk's view (admin/ask.ts), which may still be loading. */
function adminHeader(view: AdminRoute['view']): { readonly text?: string; readonly action?: ComponentChildren } {
  switch (view) {
    case 'admin-targets':
      return {
        text: t('admin.text'),
        action: (
          <a href={href({ view: 'admin-new', from: null })} class="ds-button primary" data-testid="app-admin-add">
            <Icon icon={plus} />
            {t('admin.add')}
          </a>
        ),
      };
    case 'admin-new':
    case 'admin-target':
      return { text: t('admin.editor.text') };
    case 'admin-keys':
      return {
        text: t('keys.text'),
        action: (
          <Button variant="primary" icon={plus} testId="app-keys-make" onClick={() => askAdmin('key')}>
            {t('keys.make')}
          </Button>
        ),
      };
    case 'admin-users':
      return {
        text: t('users.text'),
        action: (
          <Button variant="primary" icon={plus} testId="app-admin-users-invite" onClick={() => askAdmin('invite')}>
            {t('users.invite')}
          </Button>
        ),
      };
    case 'admin-roles':
      return {
        text: t('roles.text'),
        action: (
          <Button variant="primary" icon={plus} testId="app-admin-roles-grant" onClick={() => askAdmin('grant')}>
            {t('roles.grant')}
          </Button>
        ),
      };
    case 'admin-agents':
      return {
        text: t('agents.text'),
        action: <AddAgent />,
      };
    case 'admin-agent-new':
      return { text: t('agents.new.text') };
    case 'admin-providers':
      return {
        text: t('providers.text'),
        action: (
          <Button variant="primary" icon={plus} testId="app-providers-add" onClick={() => askAdmin('provider')}>
            {t('providers.add')}
          </Button>
        ),
      };
    case 'admin-clients':
      return {
        text: t('clients.text'),
        action: (
          <Button variant="primary" icon={plus} testId="app-clients-add" onClick={() => askAdmin('client')}>
            {t('clients.add')}
          </Button>
        ),
      };
    case 'admin-tokens':
      return { text: t('tokens.text'), action: <NewToken /> };
    case 'admin-policy':
      return { text: t('policy.text') };
    case 'admin-settings':
      return { text: t('settings.text') };
    case 'admin-nodes':
      return { text: t('nodes.text') };
    case 'admin-operations':
      return { text: t('ops.text') };
    default:
      return {};
  }
}

/** Agents' action, Add an agent: the page's main one once the server has a model provider. Until
 * then the page's own Set up a provider is (agents/principals.tsx), and this one is plain. */
function AddAgent() {
  const provider = useProviderKnown();
  return (
    <a href={href({ view: 'admin-agent-new' })} class={`ds-button ${provider === true ? 'primary' : 'secondary'}`} data-testid="app-agents-add">
      <Icon icon={plus} />
      {t('agents.add')}
    </a>
  );
}

/** Connector tokens' main action: a person's own new token, made on their Your agents page (an
 * admin makes none for another). `--dev`'s browser is no person, and has none. A plain click asks
 * that page for its dialog; another (a new tab) just opens the page. */
function NewToken() {
  const { user } = useContext(User);
  if (user.state === 'ready' && user.me.kind === 'dev') return null;
  return (
    <a href={href({ view: 'mine' })} class="ds-button primary" data-testid="app-tokens-new" onClick={askOnClick('token')}>
      <Icon icon={plus} />
      {t('mine.tokens.new')}
    </a>
  );
}

/** What only an admin may use: a page header's action is the shell's, drawn before AdminGate
 * refuses the page to someone else, and would be a dead button beside the refusal. */
function AdminOnly({ children }: { readonly children: ComponentChildren }) {
  const { user } = useContext(User);
  return user.state === 'ready' && user.me.admin ? <>{children}</> : null;
}

/** The admin's views' root test ids. */
const ADMIN_TEST_IDS = {
  'admin-targets': 'app-admin-targets',
  'admin-new': 'app-admin-target-new',
  'admin-target': 'app-admin-target',
  'admin-keys': 'app-admin-keys',
  'admin-users': 'app-admin-users',
  'admin-roles': 'app-admin-roles',
  'admin-agents': 'app-admin-agents',
  'admin-agent-new': 'app-admin-agent-new',
  'admin-policy': 'app-admin-policy',
  'admin-clients': 'app-admin-clients',
  'admin-providers': 'app-admin-providers',
  'admin-tokens': 'app-admin-tokens',
  'admin-settings': 'app-admin-settings',
  'admin-nodes': 'app-admin-nodes',
  'admin-operations': 'app-admin-operations',
} as const;

/** A user's page: its heading is the user's id until the page has read their name (or email). */
function AdminUserPage({ route }: { readonly route: Extract<Route, { readonly view: 'admin-user' }> }) {
  const [name, setName] = useState<string | null>(null);
  return (
    <Heading.Provider value={setName}>
      <Gate testId="app-admin-user" title={name ?? route.id} text={t('users.user.text')}>
        <AdminGate route={route} />
      </Gate>
    </Heading.Provider>
  );
}

/** A recording's page: its heading is `Recording ID` until the page has read its target and start. */
function RecordingPage({ route }: { readonly route: Extract<Route, { readonly view: 'recording' }> }) {
  const [heading, setHeading] = useState<string | null>(null);
  return (
    <Heading.Provider value={setHeading}>
      <Gate testId="app-recording" title={heading ?? t('recording.title', { id: route.id })}>
        <RecordingsGate route={route} />
      </Gate>
    </Heading.Provider>
  );
}

// What a first paint doesn't need is in the views' chunks (chunk.tsx: personViews, adminViews), so
// that the JavaScript /app/ loads before any session stays under its budget (53.bundle;
// `just bundle-size`). The view's root and heading are the shell's, so the focus on
// navigation finds the heading while its body loads.

/** Whose recordings Recordings lists: every one for an auditor, else the person's own; nothing yet
 * while the user loads. */
function recordingsScope(user: UserState): string {
  if (user.state !== 'ready') return '';
  return user.me.auditor ? t('recordings.scope.every') : t('recordings.scope.own');
}

/** The recordings' views, loaded once. */
function RecordingsGate({ route }: { readonly route: RecordingsRoute }) {
  return <Chunk chunk={personViews} render={(m) => <m.RecordingsView route={route} />} />;
}

/** A person's own agents' access, loaded once. */
function MineGate() {
  const { user } = useContext(User);
  if (user.state === 'ready' && user.me.kind === 'dev') {
    return (
      <p class="view-text" data-testid="app-mine-dev">
        {t('mine.dev')}
      </p>
    );
  }
  return <Chunk chunk={personViews} render={(m) => <m.MineView />} />;
}

/** A hosted MCP client's authorization request, loaded once. `--dev`'s browser is no person: no
 * app asks it for access. */
function ConsentGate({ id }: { readonly id: string }) {
  const { user } = useContext(User);
  if (user.state === 'ready' && user.me.kind === 'dev') {
    return (
      <p class="view-text" data-testid="app-consent-dev">
        {t('consent.dev')}
      </p>
    );
  }
  return <Chunk chunk={personViews} render={(m) => <m.ConsentView id={id} />} />;
}

/** The live sessions and the audit log, for an admin or an auditor, loaded once; the forbidden
 * state for anyone else. */
function OversightGate({ route }: { readonly route: OversightRoute }) {
  const { user } = useContext(User);
  if (!(user.state === 'ready' && user.me.auditor)) return <Forbidden text={t('live.forbidden')} />;
  return <Chunk chunk={adminViews} render={(m) => <m.OversightView route={route} />} />;
}

/** The admin's views for an admin, loaded once; the forbidden state for anyone else. */
function AdminGate({ route }: { readonly route: AdminRoute }) {
  const { user } = useContext(User);
  if (!(user.state === 'ready' && user.me.admin)) return <Forbidden text={t('admin.forbidden')} />;
  return <Chunk chunk={adminViews} render={(m) => <m.AdminView route={route} />} />;
}

/** A view that needs a user: its root and heading, then its body once the user is known. */
function Gate({ testId, title, headingTestId, text, textTestId, action, children }: {
  readonly testId: string;
  readonly title: string;
  readonly headingTestId?: string | undefined;
  readonly text?: string | undefined;
  readonly textTestId?: string | undefined;
  readonly action?: ComponentChildren;
  readonly children: ComponentChildren;
}) {
  const { user, reload } = useContext(User);
  // The heading stays the same element while the user loads, so the focus on it stays too.
  return (
    <Page testId={testId} title={title} headingTestId={headingTestId} text={text} textTestId={textTestId} action={action}>
      {user.state === 'ready' ? children : user.state === 'error' ? <ErrorState message={user.message} onRetry={reload} /> : <Loading />}
    </Page>
  );
}

/** The workspace's root and heading, as `Gate`'s, but with no heading while hidden: the focus on
 * navigation goes to the first `main h1`, which must be the shown view's. Once the workspace's view
 * shows (`inner`, and the user read), the heading is its, the title of its bar. */
function WorkspaceLayer({ shown, heading, inner, paused, children }: {
  readonly shown: boolean;
  readonly heading: string;
  readonly inner: boolean;
  /** Found signed out after being signed in: the sessions stay, each waiting for the next sign-in.
   */
  readonly paused: boolean;
  readonly children: ComponentChildren;
}) {
  const { user, reload } = useContext(User);
  const drawn = user.state === 'ready' || paused;
  return (
    <div data-testid="app-session" class="view">
      {shown && !(inner && drawn) && (
        <h1 tabIndex={-1} data-testid="app-session-target" class="workspace-title" title={heading}>
          {heading}
        </h1>
      )}
      {drawn ? children : user.state === 'error' ? <ErrorState message={user.message} onRetry={reload} /> : <Loading />}
    </div>
  );
}
