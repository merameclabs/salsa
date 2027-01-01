// The live sessions: the sessions running on the server, newest first, a page of them
// and how many there are, filtered and searched by the server (with thousands
// live, the page asks for what it shows and no more). The shown page is read again every 1.5 s, so
// that it follows sessions as they start and end within 2 s; a search or a filter asks again at
// once. Each says who, where, since when, what kind, its state in a word (watched, connected,
// unattended) and who is attached and in control. An admin
// watches any session, an agent's too (the workspace's join, as a visible watcher), and ends any,
// after a confirmation; an auditor reads alone. Each shows its screen's thumbnail,
// read every second while it is on screen. Someone else's screens show
// after the person's passkey (step-up for recordings and live monitoring): while any waits for it,
// the page says so over the list, with Confirm it's you, which asks for it once for them all.
// They show as a grid of cards, each with its screen large enough to tell what is on it, or as a
// table, denser, for many sessions: the person's choice, kept on the device as the
// navigation's is (nav.ts).

import type { LiveSession, LiveSessionListQuery } from '@salsa/api';
import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { api, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { useFocusKept } from '../ds/focus-kept.ts';
import { Icon } from '../ds/icon.tsx';
import { type Path, bot, monitor, squareTerminal } from '../ds/icons.ts';
import { StatusPill, type Tone } from '../ds/pill.tsx';
import { RadioGroup } from '../ds/radio-group.tsx';
import { Select } from '../ds/select.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { askStepUp } from '../step-up.ts';
import { SEARCH_MOST_BYTES, searchTooLong } from '../search.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { ago, when } from '../when.ts';
import { Thumbnail } from './thumbnail.tsx';

/** How long after a read's answer the shown page is read again: a session that starts or ends
 * shows within 2 s, the read's own time included. */
export const LIVE_POLL_MS = 1500;

/** How many sessions a page shows at first, and how many more each Show more adds. */
export const LIVE_PAGE = 50;

/** The most sessions the page shows: the list's largest page. Past it, a search or a filter finds
 * the others. */
export const LIVE_MOST = 200;

/** How long after the last key a search asks the server. */
export const LIVE_SEARCH_MS = 300;

/** A session's card or row, as the focus kept in the list finds them, and Show more's place after
 * the last: when it goes (its last press, or a read with no more), the focus goes to the same place,
 * the first session it added, where the person was, not to the top. */
const SESSION_ITEM = '.live-card,tbody>tr,.live-more';

/** A session's controls the focus kept in the list goes to: its Watch, else its End. */
const SESSION_CONTROL = '[data-testid="app-live-watch"], [data-testid="app-live-end"]';

/** Which sessions show: every one, or one kind, or those that need a person. */
type Which = 'all' | 'terminal' | 'desktop' | 'agent' | 'needs';

/** What each `Which` asks the server for. */
const WHICH: Readonly<Record<Which, LiveSessionListQuery>> = {
  all: {},
  terminal: { kind: 'terminal', agent: false },
  desktop: { kind: 'desktop', agent: false },
  agent: { agent: true },
  needs: { needs_person: true },
};

/** How the list shows: cards (the default) or a table. */
type Shown = 'grid' | 'table';

/** Where the device keeps the person's choice. */
const SHOWN_KEY = 'salsa.live.view';

function storedShown(): Shown {
  try {
    return localStorage.getItem(SHOWN_KEY) === 'table' ? 'table' : 'grid';
  } catch {
    return 'grid';
  }
}

function storeShown(shown: Shown): void {
  try {
    localStorage.setItem(SHOWN_KEY, shown);
  } catch {
    // A browser that keeps nothing: the choice holds for this page.
  }
}

type List =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | {
      readonly state: 'ready';
      readonly items: readonly LiveSession[];
      readonly total: number;
      /** How many the read asked for. */
      readonly limit: number;
      /** Whether this admin may watch unlisted (invisible monitoring): the server allows it. */
      readonly unlistedWatch: boolean;
    };

/** A session's kind in words: an agent's says so. */
function kindText(s: LiveSession): string {
  const kind = s.kind === 'desktop' ? t('live.kind.desktop') : t('live.kind.terminal');
  return s.handle === null ? kind : t('live.kind.agent', { kind });
}

/** A session's kind as an icon: an agent's, a desktop or a terminal. */
function kindIcon(s: LiveSession): Path {
  if (s.handle !== null) return bot;
  return s.kind === 'desktop' ? monitor : squareTerminal;
}

/** When it started: how long ago, its exact time on hover. */
function Since({ s }: { readonly s: LiveSession }) {
  return (
    <time dateTime={s.started_at} title={when(s.started_at)}>
      {ago(s.started_at)}
    </time>
  );
}

/** A session's state in a word, by who is attached now: someone watches it, someone is in control
 * of it, no one is attached (an agent at work alone), or its node didn't say. */
function stateOf(s: LiveSession): { readonly tone: Tone; readonly word: string } {
  if (s.participants === null) return { tone: 'neutral', word: t('live.state.unknown') };
  if (s.participants.some((p) => p.role === 'viewer')) return { tone: 'info', word: t('live.state.watched') };
  if (s.participants.some((p) => p.role === 'controller')) return { tone: 'success', word: t('live.state.connected') };
  return { tone: 'neutral', word: t('live.state.unattended') };
}

/** The state, a dot and a word. */
function State({ s }: { readonly s: LiveSession }) {
  const { tone, word } = stateOf(s);
  return (
    <StatusPill tone={tone} testId="app-live-state">
      {word}
    </StatusPill>
  );
}

/** Who is attached: who is in control, and who watches; unknown when another node of the cluster
 * holds it and didn't say (`participants` null). It leaves out what
 * the card or the row says already (who, and the state): a person in control of their own session,
 * and no one. */
function People({ s }: { readonly s: LiveSession }) {
  const participants = s.participants;
  if (participants === null) {
    return (
      <div class="live-people" data-testid="app-live-people">
        <p data-testid="app-live-unknown">{t('live.people.unknown')}</p>
      </div>
    );
  }
  const names = (role: string) =>
    participants
      .filter((p) => p.role === role)
      .map((p) => p.name)
      .join(', ');
  // A participant is listed by a name alone (a user's name, else their email), with no id to tell
  // the owner by: only a controller listed by the very words of `who` is taken for the owner.
  const own = s.handle === null && names('controller') === s.who;
  const control = own ? '' : names('controller');
  const watching = names('viewer');
  if (control === '' && watching === '') return null;
  return (
    <div class="live-people" data-testid="app-live-people">
      {control !== '' && <p data-testid="app-live-control">{t('live.in-control', { names: control })}</p>}
      {watching !== '' && <p data-testid="app-live-watching">{t('live.watching', { names: watching })}</p>}
    </div>
  );
}

export function LiveSessions() {
  const { user } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  // Admin roles: only an admin watches another's session. A sysadmin who is an auditor too reads
  // this list and ends a session, and the server refuses their watch.
  const watches = admin && !user.me.sysadmin;
  const [list, setList] = useState<List>({ state: 'loading' });
  const [ending, setEnding] = useState<LiveSession | null>(null);
  const [said, setSaid] = useState('');
  // The sessions whose thumbnails wait for the person's passkey (someone else's screens).
  const [locked, setLocked] = useState<ReadonlySet<string>>(new Set());
  const lock = (id: string, on: boolean) =>
    setLocked((was) => {
      if (was.has(id) === on) return was;
      const next = new Set(was);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  // How many times the person gave their passkey here: the thumbnails that waited read again.
  const [confirmations, setConfirmations] = useState(0);
  const confirmScreens = () => void askStepUp('screens').then((stepped) => stepped && setConfirmations((n) => n + 1));
  // Confirm it's you goes as the screens come: the focus it had goes to the view's heading.
  const confirming = locked.size > 0;
  const confirmed = useRef(false);
  useEffect(() => {
    if (!confirming && confirmed.current && document.activeElement === document.body) document.querySelector<HTMLElement>('main h1')?.focus();
    confirmed.current = confirming;
  }, [confirming]);
  const [shown, setShown] = useState<Shown>(storedShown);
  // What is asked: the search as typed, the search asked (after a pause in the typing), which
  // sessions, and how many.
  const [typed, setTyped] = useState('');
  const [q, setQ] = useState('');
  const [which, setWhich] = useState<Which>('all');
  const [limit, setLimit] = useState(LIVE_PAGE);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const typing = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const alive = useRef(true);
  const section = useRef<HTMLDivElement>(null);
  // Which read is the latest: an older one still on its way (a poll begun before an end, or before
  // the search changed) mustn't put back what the newer one took out.
  const asked = useRef(0);
  // The query the next read asks, kept for the poll's timer.
  const query = useRef<LiveSessionListQuery>({ limit: LIVE_PAGE });
  query.current = { limit, ...(q === '' ? {} : { q }), ...WHICH[which] };
  // The query whose answer the list shows; null while it shows none.
  const listed = useRef<string | null>(null);
  // How many polls in a row have failed since the list was last read.
  const failures = useRef(0);

  const load = () => {
    clearTimeout(timer.current);
    const seq = ++asked.current;
    const ask = query.current;
    api.liveSessionList(ask).then(
      (page) => {
        if (!alive.current || seq !== asked.current) return;
        listed.current = JSON.stringify(ask);
        failures.current = 0;
        setList({ state: 'ready', items: page.items, total: page.total, limit: ask.limit ?? LIVE_PAGE, unlistedWatch: page.unlisted_watch });
        timer.current = setTimeout(load, LIVE_POLL_MS);
      },
      (e: unknown) => {
        if (!alive.current || seq !== asked.current) return;
        // One poll that fails keeps the list it would have read again, and the next still comes.
        // The second in a row says why, with Retry, so that a list nobody can read isn't shown
        // as live; so does a first read, one of another search, and at once one refused because
        // of who asks (signed out, or the role gone).
        const barred = signedOut(e) || isCode(e, 403);
        if (!barred && listed.current === JSON.stringify(ask) && ++failures.current < 2) {
          timer.current = setTimeout(load, LIVE_POLL_MS);
          return;
        }
        listed.current = null;
        failures.current = 0;
        setList({ state: 'error', message: messageOf(e) });
      },
    );
  };
  // Read at once, and again whenever what is asked changes.
  useEffect(() => {
    alive.current = true;
    load();
  }, [limit, q, which]);
  useEffect(
    () => () => {
      alive.current = false;
      clearTimeout(timer.current);
      clearTimeout(typing.current);
    },
    [],
  );

  // A session that ends while the focus is on its Watch or End: the focus goes to the same place
  // in the session now at its place, else to the view's heading.
  useFocusKept(
    {
      root: () => section.current,
      item: SESSION_ITEM,
      control: SESSION_CONTROL,
      fallback: () => document.querySelector<HTMLElement>('main h1'),
    },
    [list],
  );

  // A search longer than the server takes is refused here, with the reason, and not asked: the
  // list stays the last search's.
  const long = searchTooLong(typed);
  // A search asks after `wait` (a pause in the typing; Enter, at once), from the first page.
  const search = (value: string, wait = LIVE_SEARCH_MS) => {
    setTyped(value);
    clearTimeout(typing.current);
    if (!searchTooLong(value))
      typing.current = setTimeout(() => {
        setQ(value.trim());
        setLimit(LIVE_PAGE);
      }, wait);
  };

  // The ended row goes with the dialog, so that the dialog gives the focus to the view's heading
  // (its opener, the row's End, has gone); then the list is read again.
  const ended = (s: LiveSession, said: string) => {
    setList((shown) => (shown.state === 'ready' ? { ...shown, items: shown.items.filter((item) => item.id !== s.id) } : shown));
    setEnding(null);
    setSaid(said);
    load();
  };

  const show = (value: string) => {
    const next: Shown = value === 'table' ? 'table' : 'grid';
    storeShown(next);
    setShown(next);
  };

  // Watch (by what the session's `watch` names: an agent's desktop or its newest tty job too, whose
  // watch view takes it over and hands it back) and End, the admin's. Where the server allows it,
  // Watch unlisted too (invisible monitoring): a watch the session's participants aren't shown.
  const unlistedWatch = list.state === 'ready' && list.unlistedWatch;
  const actions = (s: LiveSession) =>
    admin ? (
      <>
        {watches && s.watch !== null && (
          <a
            href={href({ view: 'join', session: s.watch, kind: s.kind })}
            class="ds-button secondary small"
            data-testid="app-live-watch"
            aria-label={t('live.watch.label', { who: s.who, target: s.target })}
          >
            {t('live.watch')}
          </a>
        )}
        {watches && s.watch !== null && unlistedWatch && (
          <a
            href={href({ view: 'join', session: s.watch, kind: s.kind, unlisted: true })}
            class="ds-button quiet small"
            data-testid="app-live-watch-unlisted"
            aria-label={t('live.watch.unlisted.label', { who: s.who, target: s.target })}
          >
            {t('live.watch.unlisted')}
          </a>
        )}
        <Button variant="quiet" size="small" testId="app-live-end" label={t('live.end.label', { who: s.who, target: s.target })} onClick={() => setEnding(s)}>
          {t('live.end')}
        </Button>
      </>
    ) : undefined;

  const items = list.state === 'ready' ? list.items : [];
  const filtered = q !== '' || which !== 'all';
  // More match than the page shows.
  const more = list.state === 'ready' && items.length < list.total;
  return (
    <div ref={section} class="live">
      <div class="live-tools">
        <form role="search" aria-label={t('live.filters')} class="live-filters" data-testid="app-live-filters" onSubmit={(e) => {
            e.preventDefault();
            search(typed, 0);
          }}
        >
          <Field
            id="app-live-q"
            type="search"
            label={t('live.q')}
            compact
            value={typed}
            onInput={search}
            error={long ? t('search.long', { count: SEARCH_MOST_BYTES }) : undefined}
            errorTestId="app-live-q-error"
            errorAlert
          />
          <Select
            id="app-live-which"
            label={t('live.which')}
            value={which}
            onChange={(value) => {
              setWhich(value in WHICH ? (value as Which) : 'all');
              setLimit(LIVE_PAGE);
            }}
            choices={[
              { value: 'all', label: t('live.which.all') },
              { value: 'terminal', label: t('live.which.terminal') },
              { value: 'desktop', label: t('live.which.desktop') },
              { value: 'agent', label: t('live.which.agent') },
              { value: 'needs', label: t('live.which.needs') },
            ]}
          />
        </form>
        <RadioGroup
          id="app-live-view"
          legend={t('live.view')}
          name="app-live-view"
          value={shown}
          choices={[
            { value: 'grid', label: t('live.view.grid') },
            { value: 'table', label: t('live.view.table') },
          ]}
          onChange={show}
          segmented
          choiceTestId="app-live-view"
        />
      </div>
      <div class="live-bar">
        <p role="status" data-testid="app-live-count" class="view-text">
          {list.state !== 'ready' ? '' : more ? t('live.count.shown', { count: list.total, shown: items.length }) : t('live.count', { count: list.total })}
        </p>
        <p role="status" data-testid="app-live-said" class="view-text">
          {said}
        </p>
      </div>
      {confirming && (
        <div class="live-step-up" data-testid="app-live-step-up">
          <p role="status">{t('live.step-up')}</p>
          <Button size="small" testId="app-live-confirm" onClick={confirmScreens}>
            {t('step-up.confirm')}
          </Button>
        </div>
      )}
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={load} />}
      {list.state === 'ready' && items.length === 0 && <EmptyState icon={monitor} text={filtered ? t('live.none') : t('live.empty')} testId="app-live-empty" />}
      {items.length > 0 && shown === 'grid' && (
        <ul class="live-grid" aria-label={t('live.grid')} data-testid="app-live-grid">
          {items.map((s) => (
            <li key={s.id} class="ds-card live-card" data-testid="app-live-card">
              <Thumbnail session={s} confirmed={confirmations} onLocked={(on) => lock(s.id, on)} />
              <div class="live-card-words">
                <div class="live-card-head">
                  <h2 class="live-card-who" data-testid="app-live-who">
                    {s.who}
                  </h2>
                  <State s={s} />
                </div>
                <p class="live-card-where">
                  <Icon icon={kindIcon(s)} />
                  <span class="live-card-target" data-testid="app-live-target">
                    {s.target}
                  </span>
                  <span class="live-card-kind">{kindText(s)}</span>
                  <span class="live-card-since" data-testid={`app-live-${s.id}`}>
                    <Since s={s} />
                  </span>
                </p>
                <People s={s} />
              </div>
              {admin && <div class="live-card-actions">{actions(s)}</div>}
            </li>
          ))}
        </ul>
      )}
      {items.length > 0 && shown === 'table' && (
        <Table
          id="app-live-table"
          // Who and Target are names: an agent run's session is `ru-…/for:NAME`, with no space, and
          // its row widened the table past its region.
          wraps
          caption={t('live.table.caption')}
          captionHidden
          columns={[t('live.table.since'), t('live.table.screen'), t('live.table.who'), t('live.table.target'), t('live.table.state')]}
          {...(admin ? { actions: t('live.table.actions') } : {})}
          rows={items.map((s) => ({
            key: s.id,
            header: (
              <span data-testid={`app-live-${s.id}`}>
                <Since s={s} />
              </span>
            ),
            cells: [
              <Thumbnail key="screen" session={s} confirmed={confirmations} onLocked={(on) => lock(s.id, on)} />,
              <span key="who" data-testid="app-live-who">
                {s.who}
              </span>,
              // The target, and its kind under it; the state's word, and who is attached under it.
              <div key="target" class="admin-two">
                <span data-testid="app-live-target">{s.target}</span>
                <span class="admin-two-more">{kindText(s)}</span>
              </div>,
              <div key="state" class="live-attached">
                <State s={s} />
                <People s={s} />
              </div>,
            ],
            actions: actions(s),
          }))}
        />
      )}
      {more && (
        <p class="view-text live-more">
          {/* Until its read answers, so that the focus goes to the first session it added. */}
          {list.limit < LIVE_MOST ? (
            <Button testId="app-live-more" onClick={() => setLimit(Math.min(limit + LIVE_PAGE, LIVE_MOST))}>
              {t('live.more')}
            </Button>
          ) : (
            <span data-testid="app-live-most">{t('live.most', { count: LIVE_MOST })}</span>
          )}
        </p>
      )}
      <ConfirmDialog
        id="app-live-end"
        item={ending}
        title={(s) => t('live.end.title', { who: s.who, target: s.target })}
        message={() => t('live.end.message')}
        confirm={t('live.end.confirm')}
        onCancel={() => setEnding(null)}
        onConfirm={(s, fail) =>
          api.adminLiveSessionEnd(s.id).then(
            () => ended(s, t('live.ended', { who: s.who, target: s.target })),
            (e: unknown) => {
              if (notFound(e)) ended(s, t('live.gone'));
              else fail(messageOf(e));
            },
          )
        }
      />
    </div>
  );
}
