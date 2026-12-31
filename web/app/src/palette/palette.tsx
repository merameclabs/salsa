// The command palette: one search for everywhere a person goes and everything
// they do, opened by Ctrl+K (Cmd+K on a Mac) or the search button at the head of the navigation
// (views/nav.tsx, which loads this chunk at the first opening).
//
// - What it finds, as the person types: their targets (`target_list`'s `q`, asked for the longest
//   word typed, the names then matched against every word: match.ts), their runs by task (the
//   person's `run_list`, read once as it opens), the navigation's places, and actions: New task,
//   Preferences, the other theme, Sign out (not in --dev), and for an admin Add a connection and
//   Invite a person. With nothing typed, what a person most often opens it for: the targets they
//   opened last (`recent_target_list`, the five newest; none when Preferences hides Recent), then
//   the actions, then the places, each kind under its name (Recent, Actions, Pages). A sign-in by Guacamole's
//   encrypted JSON has no runs, New task or Preferences: its targets, its
//   places, the theme and Sign out. Each result is a route, or an
//   act the app already has (the theme, signing out): New task and Invite a person go to Runs and
//   Users, whose views take the intent (intent.ts).
// - The APG's combobox with a listbox: the focus stays in the field, the arrows move the active
//   result (the field's `aria-activedescendant`), Enter opens it, and the result count is said in a
//   polite status. Enter while a search is under way opens the first result once it is in. Escape
//   closes it (the ds dialog), the focus back where it was; a result's act runs once the dialog has
//   closed and given the focus back, so that what the act focuses keeps it. Its foot names those
//   keys, where a keyboard is likely (not at a phone's width).

import type { RecentTarget, Run, Target } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf } from '../api.ts';
import { NO_AUDIT_FILTER } from '../audit.ts';
import { Dialog } from '../ds/dialog.tsx';
import { Icon } from '../ds/icon.tsx';
import { type Path, bot, circleUser, logOut, monitor, play, plug, plus, squareTerminal, sunMoon, users } from '../ds/icons.ts';
import { want } from '../intent.ts';
import { type MessageKey, t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { Prefs } from '../preferences.ts';
import { NO_FILTER } from '../recordings.ts';
import { href, stepsHref } from '../routes.ts';
import { resolve, setTheme, storedTheme } from '../theme.ts';
import type { Place } from '../views/nav.tsx';
import { ranked, score, sessionCode, targetTerm } from './match.ts';

export interface PaletteProps {
  readonly open: boolean;
  /** The navigation's places, as it shows them now. */
  readonly places: readonly Place[];
  readonly admin: boolean;
  /** --dev's browser, which doesn't sign out. */
  readonly dev: boolean;
  /** A person's, who has runs and preferences; not a sign-in by Guacamole's encrypted JSON. */
  readonly person: boolean;
  readonly onClose: () => void;
  readonly onSignOut: () => void;
}

interface Result {
  /** Its key among the results. */
  readonly id: string;
  readonly icon: Path;
  readonly text: string;
  readonly kind: string;
  /** Its kind's place in the list among equal matches: targets, runs, places, actions. */
  readonly order: number;
  readonly score: number;
  readonly act: () => void;
}

/** Goes to `url`: to the page shown now in place, with no second entry in the history. */
function to(url: string): void {
  go(url, url === location.pathname + location.search ? { replace: true } : {});
}

/** The most runs it lists, and the most recent targets with nothing typed. */
const RUNS = 5;
const RECENT = 5;

/** Agents' pages after its first (the service principals, which Agents opens on), for an admin. */
const AGENT_PAGES = [
  ['admin-providers', 'agents.nav.providers'],
  ['admin-clients', 'agents.nav.clients'],
  ['admin-tokens', 'agents.nav.tokens'],
  ['admin-policy', 'agents.nav.policy'],
  ['admin-settings', 'agents.nav.settings'],
] as const satisfies readonly (readonly [string, MessageKey])[];

export function Palette({ open, places, admin, dev, person, onClose, onSignOut }: PaletteProps) {
  const field = useRef<HTMLInputElement>(null);
  const [typed, setTyped] = useState('');
  // The result the person moved to (by its id), which stays active as results come in; none: the
  // first.
  const [active, setActive] = useState<string | null>(null);
  // The targets the server found for a term; the last answer stays shown (matched again against
  // what is typed now) until the next comes.
  const [found, setFound] = useState<{ readonly term: string; readonly targets: readonly Target[] } | null>(null);
  const [runs, setRuns] = useState<readonly Run[] | null>(person ? null : []);
  // The targets opened last, shown with nothing typed; a read that fails shows none.
  const [recent, setRecent] = useState<readonly RecentTarget[]>([]);
  const showRecent = useContext(Prefs).preferences.recent_targets;
  useEffect(() => {
    if (!showRecent) return;
    api.recentTargetList().then(
      (list) => setRecent(list.items.slice(0, RECENT)),
      () => {},
    );
  }, []);
  // Each read's own failure, so that a search that answers doesn't hide the runs' failure.
  const [runsError, setRunsError] = useState('');
  const [targetsError, setTargetsError] = useState('');
  // Enter pressed while a search was under way, before any arrow: the first result, once it is in.
  const entered = useRef(false);
  // The act chosen, run once the dialog has closed.
  const chosen = useRef<(() => void) | null>(null);

  useEffect(() => {
    if (!person) return;
    api.runList().then(
      (list) => setRuns(list.items),
      (e: unknown) => {
        setRuns([]);
        setRunsError(messageOf(e));
      },
    );
  }, []);
  const term = targetTerm(typed);
  useEffect(() => {
    if (term === null) return undefined;
    const abort = new AbortController();
    // A pause for the next key, so that a word typed fast is one search.
    const timer = setTimeout(() => {
      api.targetList({ q: term, limit: 20 }, { signal: abort.signal }).then(
        (list) => {
          setFound({ term, targets: list.items });
          setTargetsError('');
        },
        (e: unknown) => {
          if (abort.signal.aborted) return;
          setFound({ term, targets: [] });
          setTargetsError(messageOf(e));
        },
      );
    }, 100);
    return () => {
      clearTimeout(timer);
      abort.abort();
    };
  }, [term]);

  const all: Result[] = [];
  const add = (id: string, icon: Path, text: string, kind: string, order: number, act: () => void) => {
    const s = score(text, typed);
    if (s !== null) all.push({ id, icon, text, kind, order, score: s, act });
  };
  // With nothing typed, the actions come before the places, which the navigation has too.
  const empty = typed.trim() === '';
  for (const target of term !== null ? (found?.targets ?? []) : empty ? recent : []) {
    const terminal = target.kind === 'ssh';
    add(`target ${target.name}`, terminal ? squareTerminal : monitor, target.name, t(terminal ? 'palette.kind.terminal' : 'palette.kind.desktop'), 0, () => to(href({ view: 'session', target: target.name })));
  }
  if (typed.trim() !== '') {
    let listed = 0;
    for (const run of runs ?? []) {
      if (listed === RUNS || score(run.task, typed) === null) continue;
      listed += 1;
      add(`run ${run.id}`, play, run.task, t('palette.kind.run', { target: run.target }), 1, () => to(stepsHref(run)));
    }
  }
  // A session's code (an RDP target's client name): its recordings and its audit log, where the
  // person has those pages.
  const code = sessionCode(typed);
  if (code !== null) {
    for (const place of places) {
      const url =
        place.id === 'recordings'
          ? href({ view: 'recordings', filter: { ...NO_FILTER, q: code } })
          : place.id === 'audit'
            ? href({ view: 'audit', filter: { ...NO_AUDIT_FILTER, subject: code } })
            : null;
      if (url !== null) {
        all.push({ id: `session ${place.id}`, icon: place.icon, text: code, kind: place.text, order: 0, score: 0, act: () => to(url) });
      }
    }
  }
  const page = t('palette.kind.page');
  for (const place of places) add(`place ${place.id}`, place.icon, place.text, page, empty ? 4 : 2, () => to(place.href));
  // Agents' own pages: "providers" finds Model providers, which a new server needs first.
  if (admin) {
    for (const [view, label] of AGENT_PAGES) add(`place ${view}`, bot, t(label), page, empty ? 4 : 2, () => to(href({ view })));
  }
  const action = t('palette.kind.action');
  if (person) {
    add('new-task', plus, t('runs.new.open'), action, 3, () => {
      to(href({ view: 'runs' }));
      want('new-task');
    });
  }
  if (admin) {
    add('add-target', plug, t('home.add-target'), action, 3, () => to(href({ view: 'admin-new', from: null })));
    add('invite', users, t('users.invite.title'), action, 3, () => {
      to(href({ view: 'admin-users', q: '' }));
      want('invite');
    });
  }
  if (person) add('preferences', circleUser, t('user.preferences'), action, 3, () => to(href({ view: 'preferences' })));
  const dark = resolve(storedTheme()) === 'dark';
  add('theme', sunMoon, t(dark ? 'palette.theme.light' : 'palette.theme.dark'), action, 3, () => setTheme(dark ? 'light' : 'dark'));
  if (!dev) add('sign-out', logOut, t('user.sign-out'), action, 3, onSignOut);
  const results = ranked(all);

  const loading = (term !== null && found?.term !== term) || (typed.trim() !== '' && runs === null);
  const at = Math.max(0, results.findIndex((r) => r.id === active));
  const choose = (result: Result | undefined) => {
    if (result === undefined) return;
    chosen.current = result.act;
    onClose();
  };
  // The dialog (a child, whose layout effect runs first) has closed and given the focus back.
  useLayoutEffect(() => {
    const act = chosen.current;
    if (open || act === null) return;
    chosen.current = null;
    act();
  }, [open]);
  // The active result in view, as the arrows move it.
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' });
  }, [at, results.length]);
  useEffect(() => {
    if (loading || !entered.current) return;
    entered.current = false;
    choose(results[0]);
  }, [loading]);

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (results.length === 0) return;
      entered.current = false;
      const step = e.key === 'ArrowDown' ? 1 : -1;
      setActive(results[(at + step + results.length) % results.length]?.id ?? null);
    } else if (e.key === 'Enter' && !e.isComposing) {
      e.preventDefault();
      if (loading && active === null) entered.current = true;
      else choose(results[at]);
    }
  };
  const status = loading ? t('palette.searching') : results.length === 0 ? t('palette.none', { typed: typed.trim() }) : t('palette.count', { count: results.length });
  const optionId = (i: number) => `app-palette-option-${i}`;
  // With nothing typed the results stand under their kinds' names: the targets opened last, the
  // actions, the pages (each a run of the ranked list, whose kinds are together then). A group's
  // name says its kind, so a row's own kind is for a screen reader alone, but a target's.
  const from = (order: number) => {
    const first = results.findIndex((r) => r.order >= order);
    return first === -1 ? results.length : first;
  };
  const groups = empty
    ? [
        { id: 'recent', name: t('palette.group.recent'), from: 0, to: from(1) },
        { id: 'actions', name: t('palette.group.actions'), from: from(1), to: from(4) },
        { id: 'pages', name: t('palette.group.pages'), from: from(4), to: results.length },
      ]
    : null;
  const option = (result: Result, i: number) => (
    <div
      key={result.id}
      id={optionId(i)}
      role="option"
      aria-selected={i === at ? 'true' : 'false'}
      data-testid="app-palette-option"
      onMouseMove={() => i !== at && setActive(result.id)}
      onClick={() => choose(result)}
    >
      <Icon icon={result.icon} />
      <span class="palette-text" title={result.text}>
        {result.text}
      </span>{' '}
      <span class="palette-kind" data-unseen={groups !== null && result.order > 0 ? '' : undefined} title={result.kind}>
        {result.kind}
      </span>
    </div>
  );
  const error = targetsError !== '' ? targetsError : runsError;

  return (
    <Dialog id="app-palette" class="palette" open={open} title={t('palette.title')} onClose={onClose} initialFocus={field}>
      <input
        ref={field}
        id="app-palette-field"
        class="palette-field"
        data-testid="app-palette-field"
        type="text"
        role="combobox"
        aria-label={t('palette.label')}
        placeholder={t('palette.placeholder')}
        aria-expanded={results.length > 0 ? 'true' : 'false'}
        aria-controls="app-palette-list"
        aria-autocomplete="list"
        aria-activedescendant={results.length > 0 ? optionId(at) : undefined}
        autocomplete="off"
        spellcheck={false}
        value={typed}
        onInput={(e) => {
          setTyped(e.currentTarget.value);
          setActive(null);
          entered.current = false;
        }}
        onKeyDown={onKeyDown}
      />
      {results.length > 0 && (
        <div ref={list} id="app-palette-list" class="palette-list" role="listbox" aria-label={t('palette.results')}>
          {groups === null
            ? results.map(option)
            : groups.map(
                (group) =>
                  group.to > group.from && (
                    <div key={group.name} role="group" aria-labelledby={`app-palette-group-${group.id}`} class="palette-group">
                      <div id={`app-palette-group-${group.id}`} class="palette-group-name" data-testid="app-palette-group">
                        {group.name}
                      </div>
                      {results.slice(group.from, group.to).map((result, k) => option(result, group.from + k))}
                    </div>
                  ),
              )}
        </div>
      )}
      <div class="palette-foot">
        <p class="palette-status" role="status" data-testid="app-palette-status">
          {status}
        </p>
        {/* The keys, for someone who sees them: the field's role says them to a screen reader. */}
        <p class="palette-keys" aria-hidden="true" data-testid="app-palette-keys">
          <span>
            <kbd>↑</kbd>
            <kbd>↓</kbd> {t('palette.keys.move')}
          </span>
          <span>
            <kbd>{t('palette.keys.enter')}</kbd> {t('palette.keys.open')}
          </span>
          <span>
            <kbd>{t('palette.keys.escape')}</kbd> {t('palette.keys.close')}
          </span>
        </p>
      </div>
      {error !== '' && (
        <p class="palette-error" data-testid="app-palette-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}
