// The navigation: Salsa's mark at its head, the places in groups (the person's work; for an
// admin or an auditor, Oversight: what goes on now and what went on; for an admin, Administration:
// what the server is set up with), each with an icon and its name, and the user's menu at its foot. Its forms are nav.ts's: beside the page, whole or collapsed to its
// icons (each name then a tooltip, and still the link's accessible name); and, under a phone's
// width, a bar across the top whose menu button opens it over the page.
//
// - The button at its head collapses and expands it in a wide window, and the choice is kept
//   (nav.ts). In a narrower one it opens the whole navigation over the page: Escape, a press
//   outside it, the focus leaving it or a navigation closes that again.
// - Inbox's and Runs' counts are badges, each a box of one size whether it shows a number or not,
//   so that nothing moves when something comes or goes. The link's name says each count in words
//   for a screen reader, and a count that rises is said once in a polite live region.
// - On a phone, whose places are in the closed menu, the bar says what waits, as a link to it:
//   home, where the runs that need the person are first, or the Inbox when no run does.
// - A page with no user yet (anyone signed out; sign-in, first run and an invitation until
//   someone is known to be signed in) is `bare`: the mark alone, and no navigation.
// - Search, at the head of the places, opens the command palette, as Ctrl+K
//   (Cmd+K on a Mac) does anywhere but in a session that has the keyboard, whose target has the
//   key. The palette is in the person's views' chunk (person-views.ts), loaded at its first opening.
//   Preferences can turn the key off (`palette_key`): then Ctrl+K is the browser's everywhere, and
//   the button no longer names the key (its hint, its tooltip, its `aria-keyshortcuts`).

import { Fragment } from 'preact';
import { useCallback, useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { messageOf } from '../api.ts';
import { NO_AUDIT_FILTER } from '../audit.ts';
import { type Counts, badgeText, inboxCount, runsWords, waitingWords } from '../confirms/waiting.ts';
import { Icon } from '../ds/icon.tsx';
import {
  type Path,
  appWindow,
  bot,
  circleCheck,
  circleUser,
  film,
  graduationCap,
  inbox,
  menu,
  monitor,
  panelLeft,
  play,
  plug,
  radio,
  scrollText,
  search,
  server,
  users,
} from '../ds/icons.ts';
import { Mark } from '../ds/mark.tsx';
import { Menu, type MenuItem } from '../ds/menu.tsx';
import { THIRD_PARTY_NOTICES } from '../licences.ts';
import { t } from '../messages/index.ts';
import { type Layout, type Where, collapsedIn, currentLayout, onLayout, setNav, storedNav } from '../nav.ts';
import { go } from '../navigate.ts';
import { Prefs } from '../preferences.ts';
import { NO_FILTER } from '../recordings.ts';
import { BASE, type Route, href, isAdmin, isAgents, isPeople, isRecordings, isWorkspace } from '../routes.ts';
import { signOut } from '../sign-in.ts';
import { onTheme, setTheme, storedTheme, type ThemeChoice } from '../theme.ts';
import { personViews } from './chunk.tsx';
import type { UserState } from './user.ts';

/** The navigation's form now, and its button. */
export interface Nav {
  readonly layout: Layout;
  /** Whether it shows its names: expanded beside the page, or opened over it. */
  readonly full: boolean;
  /** Whether it is opened over the page (never in a wide window). */
  readonly over: boolean;
  /** The button: collapses or expands it in a wide window (kept), else opens or closes it. */
  readonly toggle: () => void;
  readonly close: () => void;
}

/** The navigation's form `where` the person is, read before the first render, so that nothing
 * flashes; `key` changes at each navigation, which closes what was opened over the page. */
export function useNav(where: Where, key: string): Nav {
  const [layout, setLayout] = useState(currentLayout);
  const [choices, setChoices] = useState(() => ({ pages: storedNav('pages'), session: storedNav('session') }));
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const stop = onLayout((next) => {
      setLayout(next);
      setOpen(false);
    });
    // A window resized between the first render and now (the page still loading) changed no query
    // this listened to: read it again.
    setLayout(currentLayout());
    return stop;
  }, []);
  useEffect(() => setOpen(false), [key]);
  const collapsed = collapsedIn(layout, where, choices[where]);
  const toggle = useCallback(() => {
    if (layout !== 'wide') {
      setOpen((now) => !now);
      return;
    }
    setNav(where, !collapsed);
    setChoices((now) => ({ ...now, [where]: !collapsed }));
  }, [layout, where, collapsed]);
  const close = useCallback(() => setOpen(false), []);
  return { layout, full: layout === 'wide' ? !collapsed : open, over: layout !== 'wide' && open, toggle, close };
}

/** One place of the navigation. */
export interface Place {
  /** Its test id is `app-nav-ID`, and its badge's `app-nav-ID-badge`. */
  readonly id: string;
  readonly href: string;
  readonly icon: Path;
  readonly text: string;
  readonly current: boolean;
  /** Its count: the badge's text ('' for none) and the same in words for the link's name. */
  readonly badge?: { readonly text: string; readonly words: string };
}

export interface SideNavProps {
  readonly nav: Nav;
  /** The mark alone: a page with no user yet. */
  readonly bare: boolean;
  readonly route: Route;
  readonly user: UserState;
  readonly counts: Counts;
  /** The selected tab's URL and how many are open, while any is. */
  readonly sessions: { readonly href: string; readonly count: number } | null;
  /** What the live region says: the counts in words, when one rose. */
  readonly said: string;
  readonly onSignedOut: () => void;
}

export function SideNav({ nav, bare, route, user, counts, sessions, said, onSignedOut }: SideNavProps) {
  const side = useRef<HTMLElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const { over, close } = nav;

  // Opened over the page: a press outside it closes it.
  useEffect(() => {
    if (!over) return undefined;
    const outside = (e: PointerEvent) => {
      if (side.current !== null && !side.current.contains(e.target as Node)) close();
    };
    document.addEventListener('pointerdown', outside, true);
    return () => document.removeEventListener('pointerdown', outside, true);
  }, [over, close]);
  // Escape closes it, the focus back on its button (the user's menu takes its own Escape first).
  const onKeyDown = (e: KeyboardEvent) => {
    // The palette's dialog, in the banner, has its own.
    if (!over || e.key !== 'Escape' || e.defaultPrevented || (e.target instanceof Element && e.target.closest('dialog') !== null)) return;
    e.preventDefault();
    close();
    button.current?.focus();
  };
  // The focus going on into the page closes it: nothing focused is ever under it.
  const onFocusOut = (e: FocusEvent) => {
    const to = e.relatedTarget as Node | null;
    if (over && to !== null && side.current?.contains(to) !== true) close();
  };
  // A link of it closes it too, the current page's included (which is no navigation).
  const onClick = (e: MouseEvent) => {
    if (over && e.target instanceof Element && e.target.closest('a') !== null) close();
  };
  // Under a phone's width the places are hidden when it closes: the focus, if it was on one (the
  // current page's link, or the window narrowed), goes to the button, never to nothing.
  const panel = useRef<HTMLDivElement>(null);
  const hidden = nav.layout === 'phone' && !over;
  useLayoutEffect(() => {
    if (hidden && panel.current?.contains(document.activeElement) === true) button.current?.focus();
  }, [hidden]);

  const me = user.state === 'ready' ? user.me : null;
  const paletteKeyOn = useContext(Prefs).preferences.palette_key;
  const palette = usePalette(!bare && me !== null && paletteKeyOn, onSignedOut);
  const work: Place[] = [{ id: 'targets', href: BASE, icon: monitor, text: t('nav.targets'), current: route.view === 'home' }];
  if (sessions !== null) {
    work.push({ id: 'sessions', href: sessions.href, icon: appWindow, text: t('nav.sessions', { count: sessions.count }), current: isWorkspace(route) });
  }
  const oversight: Place[] = [];
  const admin: Place[] = [];
  // A sign-in by Guacamole's encrypted JSON has its connections alone.
  if (me !== null && me.kind !== 'guacamole_json') {
    work.push(
      { id: 'runs', href: href({ view: 'runs' }), icon: play, text: t('nav.runs'), current: route.view === 'runs', badge: { text: badgeText(counts.runs), words: runsWords(counts) } },
      {
        id: 'inbox',
        href: href({ view: 'inbox' }),
        icon: inbox,
        text: t('nav.inbox'),
        current: route.view === 'inbox' || route.view === 'confirm',
        badge: { text: badgeText(inboxCount(counts)), words: waitingWords(counts) },
      },
      { id: 'recordings', href: href({ view: 'recordings', filter: NO_FILTER }), icon: film, text: t('nav.recordings'), current: isRecordings(route) },
      { id: 'skills', href: href({ view: 'skills' }), icon: graduationCap, text: t('nav.skills'), current: route.view === 'skills' },
    );
    if (me.auditor) {
      oversight.push(
        { id: 'live', href: href({ view: 'live' }), icon: radio, text: t('nav.live'), current: route.view === 'live' },
        { id: 'audit', href: href({ view: 'audit', filter: NO_AUDIT_FILTER }), icon: scrollText, text: t('nav.audit'), current: route.view === 'audit' },
      );
    }
    if (me.admin) {
      admin.push(
        { id: 'admin', href: href({ view: 'admin-targets', q: '' }), icon: plug, text: t('nav.admin'), current: isAdmin(route) && !isPeople(route) && !isAgents(route) && route.view !== 'admin-nodes' && route.view !== 'admin-operations' },
        { id: 'users', href: href({ view: 'admin-users', q: '' }), icon: users, text: t('nav.users'), current: isPeople(route) },
        { id: 'agents', href: href({ view: 'admin-agents' }), icon: bot, text: t('nav.agents'), current: isAgents(route) },
        { id: 'nodes', href: href({ view: 'admin-nodes' }), icon: server, text: t('nav.nodes'), current: route.view === 'admin-nodes' },
        { id: 'operations', href: href({ view: 'admin-operations' }), icon: circleCheck, text: t('nav.operations'), current: route.view === 'admin-operations' },
      );
    }
  }
  // The groups under the person's work, each with its name (its list's name too).
  const groups = [
    { id: 'oversight', name: t('nav.group.oversight'), places: oversight },
    { id: 'administration', name: t('nav.group.admin'), places: admin },
  ];
  // What a phone's bar says: the runs, whose confirmations and replies the Inbox counts too.
  const waits = runsWords(counts) || waitingWords(counts);
  // Collapsed, a name is the link's tooltip (and still its accessible name).
  const tips = !nav.full && nav.layout !== 'phone';
  const label = nav.layout === 'phone' ? t('nav.menu') : nav.full ? t('nav.collapse') : t('nav.expand');

  return (
    <header class="shell-banner" ref={side} onKeyDown={onKeyDown} onFocusOut={onFocusOut} onClick={onClick}>
      <div class="shell-head">
        {!bare && (
          <button
            type="button"
            ref={button}
            class="ds-button quiet icon shell-toggle"
            data-testid="app-nav-toggle"
            aria-expanded={nav.full ? 'true' : 'false'}
            aria-controls="app-nav-panel"
            aria-label={label}
            title={label}
            onClick={nav.toggle}
          >
            <Icon icon={nav.layout === 'phone' ? menu : panelLeft} />
          </button>
        )}
        <a href={BASE} class="shell-brand" data-testid="app-nav-home" aria-label={t('nav.home')} title={tips && !bare ? t('nav.home') : undefined}>
          <Mark class="shell-mark" />
          <span class="shell-brand-name">{t('app.name')}</span>
        </a>
      </div>
      {!bare && nav.layout === 'phone' && waits !== '' && (
        <a href={counts.runs > 0 ? BASE : href({ view: 'inbox' })} class="shell-waits" data-testid="app-nav-waits" onClick={() => scrollTo(0, 0)}>
          {waits}
        </a>
      )}
      {!bare && (
        <div class="shell-panel" id="app-nav-panel" ref={panel} hidden={hidden}>
          {me !== null && <SearchButton tip={tips} keyOn={paletteKeyOn} onClick={palette.show} />}
          <nav class="shell-nav" aria-label={t('nav.label')}>
            <ul data-testid="app-nav-work">
              {work.map((place) => (
                <PlaceLink key={place.id} place={place} tip={tips} />
              ))}
            </ul>
            {groups.map(
              (group) =>
                group.places.length > 0 && (
                  <Fragment key={group.id}>
                    <p class="shell-nav-group" id={`app-nav-${group.id}-label`}>
                      <span>{group.name}</span>
                    </p>
                    <ul aria-labelledby={`app-nav-${group.id}-label`} data-testid={`app-nav-${group.id}`}>
                      {group.places.map((place) => (
                        <PlaceLink key={place.id} place={place} tip={tips} />
                      ))}
                    </ul>
                  </Fragment>
                ),
            )}
          </nav>
          {me !== null && (
            <div class="shell-user">
              <UserMenu dev={me.kind === 'dev'} json={me.kind === 'guacamole_json'} who={me.email ?? me.name ?? me.id} onSignedOut={onSignedOut} />
            </div>
          )}
        </div>
      )}
      {!bare && me !== null && palette.draw([...work, ...oversight, ...admin], me.admin, me.kind === 'dev', me.kind !== 'guacamole_json')}
      {!bare && (
        <p class="visually-hidden" role="status" data-testid="app-nav-said">
          {said}
        </p>
      )}
    </header>
  );
}

function PlaceLink({ place, tip }: { readonly place: Place; readonly tip: boolean }) {
  const words = place.badge?.words ?? '';
  return (
    <li>
      <a
        href={place.href}
        data-testid={`app-nav-${place.id}`}
        aria-current={place.current ? 'page' : undefined}
        title={tip ? (words === '' ? place.text : `${place.text} ${words}`) : undefined}
      >
        <Icon icon={place.icon} />
        <span class="shell-nav-name">{place.text}</span>
        {/* Always there, the same size: empty (and unseen) while nothing waits. The link's name
            says each count in words instead of the badge's sum, for a screen reader alone. */}
        {place.badge !== undefined && (
          <span class="shell-badge" data-testid={`app-nav-${place.id}-badge`} aria-hidden="true">
            {place.badge.text}
          </span>
        )}
        {words !== '' && <span class="visually-hidden">{` ${words}`}</span>}
      </a>
    </li>
  );
}

/** The user's menu: the theme, Preferences, the third-party notices, and signing out (but in
 * --dev); a sign-in by Guacamole's encrypted JSON (`json`) has the theme, the notices and signing
 * out alone. */
function UserMenu({ dev, json, who, onSignedOut }: { readonly dev: boolean; readonly json: boolean; readonly who: string; readonly onSignedOut: () => void }) {
  const [theme, setChoice] = useState<ThemeChoice>(storedTheme);
  useEffect(() => onTheme(setChoice), []);
  const radioItem = (choice: ThemeChoice, text: string, first: boolean): MenuItem => ({
    id: `theme-${choice}`,
    text,
    kind: 'radio',
    checked: theme === choice,
    testId: `app-menu-theme-${choice}`,
    ...(first ? { group: t('user.theme.group') } : {}),
    onSelect: () => setTheme(choice),
  });
  const items: MenuItem[] = [
    radioItem('light', t('user.theme.light'), true),
    radioItem('dark', t('user.theme.dark'), false),
    radioItem('system', t('user.theme.system'), false),
  ];
  if (!json) {
    items.push({ id: 'preferences', text: t('user.preferences'), separated: true, testId: 'app-menu-preferences', onSelect: () => go(href({ view: 'preferences' })) });
  }
  // --dev's browser isn't a person who signs in: no apps or tokens act for it, nor for a JSON
  // sign-in.
  if (!dev && !json) items.push({ id: 'mine', text: t('user.mine'), testId: 'app-menu-mine', onSelect: () => go(href({ view: 'mine' })) });
  // The copyright notices and licences of what Salsa is built from, which the server serves as
  // text (/licences/): in a tab of its own, since it is no view of the app.
  items.push({ id: 'licences', text: t('user.licences'), testId: 'app-menu-licences', onSelect: () => void window.open(THIRD_PARTY_NOTICES, '_blank', 'noopener') });
  if (!dev) {
    items.push({
      id: 'sign-out',
      text: t('user.sign-out'),
      separated: true,
      testId: 'app-menu-sign-out',
      onSelect: () => signOutNow(onSignedOut),
    });
  }
  const name = dev ? t('user.dev') : who;
  // The name is cut short when it is long, and unseen collapsed: it is the button's tooltip too.
  return (
    <Menu
      id="app-user-menu"
      button={
        <>
          <Icon icon={circleUser} />
          <span class="shell-user-name">{name}</span>
        </>
      }
      tip={name}
      items={items}
      listTestId="app-user-menu-list"
    />
  );
}

/** Signs out, and goes to sign-in: the user's menu's Sign out, and the palette's. */
export function signOutNow(onSignedOut: () => void): void {
  // This browser's notifications end with the sign-out, first, while the session
  // can still tell the server. notify.ts is in the person's views' chunk, which Preferences shows
  // it in: most often loaded already.
  void personViews.get()
    .then((views) => views.offAtSignOut())
    .catch(() => {})
    .then(signOut)
    .catch(() => {})
    .then(() => {
      onSignedOut();
      go(href({ view: 'sign-in', returnTo: null, loginError: null }));
    });
}

// The command palette is in the person's views' chunk (person-views.ts), loaded
// at its first opening if no view has loaded it yet. The entry has its button and its key alone.

/** Whether the palette's key is Cmd (a Mac's) rather than Ctrl. */
export const MAC = /Mac|iPhone|iPad/.test(navigator.platform);

/** Whether a key event is the palette's: Ctrl+K, or Cmd+K on a Mac. */
function paletteKey(e: KeyboardEvent): boolean {
  return (MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'k';
}

/** Whether a key event goes to a session's own keyboard (a terminal's or a desktop's), which has
 * Ctrl+K for its target: there only the button opens the palette, or the key once the escape chord
 * has taken the focus out of the session. */
function inSession(e: KeyboardEvent): boolean {
  return e.composedPath().some((node) => node instanceof Element && (node.localName === 'salsa-terminal' || node.localName === 'salsa-desktop'));
}

/** The palette (opened by `show`, and by Ctrl+K while `keyOn`) and what it draws: its dialog, and
 * the words when its chunk failed to load. Both are drawn in the navigation's banner, out of the
 * places' panel, which a phone's width hides while its menu is closed. */
function usePalette(keyOn: boolean, onSignedOut: () => void) {
  const [module, setModule] = useState<typeof import('../person-views.ts') | null>(null);
  // Each opening a new palette, its search empty (0: never opened).
  const [opened, setOpened] = useState(0);
  const [open, setOpen] = useState(false);
  const isOpen = useRef(false);
  const [failed, setFailed] = useState('');
  const show = useCallback(() => {
    setFailed('');
    personViews.get().then(
      (m) => {
        if (isOpen.current) return;
        isOpen.current = true;
        setModule(() => m);
        setOpened((n) => n + 1);
        setOpen(true);
      },
      (e: unknown) => setFailed(messageOf(e)),
    );
  }, []);
  const close = useCallback(() => {
    isOpen.current = false;
    setOpen(false);
  }, []);
  useEffect(() => {
    if (!keyOn) return undefined;
    const onKey = (e: KeyboardEvent) => {
      if (!paletteKey(e) || e.defaultPrevented || inSession(e)) return;
      // Another dialog has the page: the palette waits for it to close.
      if (!isOpen.current && document.querySelector('dialog:modal') !== null) return;
      e.preventDefault();
      if (isOpen.current) close();
      else show();
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [keyOn, show, close]);
  const draw = (places: readonly Place[], admin: boolean, dev: boolean, person: boolean) => (
    <>
      {failed !== '' && (
        <p class="shell-search-failed" role="alert">
          {failed}
        </p>
      )}
      {module !== null && opened > 0 && (
        <module.Palette key={opened} open={open} places={places} admin={admin} dev={dev} person={person} onClose={close} onSignOut={() => signOutNow(onSignedOut)} />
      )}
    </>
  );
  return { show, draw };
}

/** The palette's button, at the head of the places: it names the key while the key is on. */
function SearchButton({ tip, keyOn, onClick }: { readonly tip: boolean; readonly keyOn: boolean; readonly onClick: () => void }) {
  const name = t('palette.open');
  const keys = t(MAC ? 'palette.key.mac' : 'palette.key');
  return (
    <button
      type="button"
      class="shell-search"
      data-testid="app-nav-search"
      aria-keyshortcuts={keyOn ? (MAC ? 'Meta+K' : 'Control+K') : undefined}
      title={tip ? (keyOn ? `${name} (${keys})` : name) : undefined}
      onClick={onClick}
    >
      <Icon icon={search} />
      <span class="shell-nav-name">{name}</span>
      {keyOn && (
        <kbd class="shell-search-key" aria-hidden="true" data-testid="app-nav-search-key">
          {keys}
        </kbd>
      )}
    </button>
  );
}
