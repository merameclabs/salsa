// Home: the targets the user may use, searched by name, drawn by
// @salsa/elements' `<salsa-targets>`, the picker an embedder
// gets: each change of the search asks target_list, and an older answer that comes later is
// dropped; Show more follows next_cursor; a live region says how many show. The search is the URL's
// `q` (kept there with replaceState). Above them, an admin may have the checklist
// (views/checklist.tsx), and, while any is, how many sessions are live now, with a link to them. Below
// the search and above the list (the element's slot `above`), the targets the person opened last
// (views/recent.tsx), while the search is empty, unless their preferences
// hide them, and once the person has more targets than Recent holds (`RECENT_FROM`: with fewer, the
// list under it is as short, and Recent would only say it twice): so the search is still the first
// stop by Tab, and a search's Tab goes on to what matches. While Recent shows, the full list has its own heading, "All targets" (the slot
// `heading`), with the count beside it, as Guacamole's "All Connections": the count is always just
// above the list it counts.
//
// Above it all, from the agent views' chunk (views/home-agents.tsx), the task box, "What should
// an agent do?" (the runs view's form), and what needs the person and what runs now (nothing of
// them while there is nothing to say). Each target's card says Open, and
// has Give a task (the element's `tasks`, and Recent's own), which chooses it in the task box. A
// person with no targets sees the element's empty state, which says who gives them; an admin, with
// Add a connection under it.
//
// Each target its list and Recent show is noted with its kind (known-targets.ts), so that its tab
// opens its session at once, without asking `target_get` first.

import type { SalsaTargetsElement, TargetSource, TargetsMessages } from '@salsa/elements';
// The list elements alone: home loads no session code (the client's chunk has the rest).
import { TARGETS_MESSAGES } from '@salsa/elements/lists';
import { useContext, useMemo, useRef, useState } from 'preact/hooks';

import type { WorkspaceTab } from '../workspace/model.ts';

import { api, messageOf } from '../api.ts';
import { t } from '../messages/index.ts';
import { noteTargets } from '../known-targets.ts';
import { href } from '../routes.ts';
import { takeEarlyTargets } from '../runs/choices.ts';
import { Checklist } from './checklist.tsx';
import { Chunk, personViews } from './chunk.tsx';
import { HomeFolders } from './folders.tsx';
import { LiveNow } from './live-now.tsx';
import { RecentTargets, useRecentTargets } from './recent.tsx';
import { User, isJsonSignIn } from './user.ts';

/** Recent shows once the person has more targets than this, as many as it holds. */
export const RECENT_FROM = 6;

/** The performance mark home's first list sets (the app's measure). */
export const HOME_READY_MARK = 'salsa-app-home';

/** Home's target picker: focused, it focuses its search. */
export function targetPicker(): SalsaTargetsElement | null {
  return document.querySelector('salsa-targets');
}

/** The picker's words, the app's. */
function messages(): TargetsMessages {
  return {
    search: t('home.search.label'),
    list: t('home.targets.label'),
    count: (count) => t('home.count', { count }),
    empty: t('home.empty'),
    noneMatch: (q) => t('home.none-match', { q }),
    more: t('home.more'),
    loading: t('state.loading'),
    retry: t('state.retry'),
    kind: (kind) => (kind === 'ssh' || kind === 'vnc' || kind === 'rdp' ? t(`kind.${kind}`) : kind),
    open: t('home.open'),
    task: t('home.task.give'),
    taskLabel: (target) => t('home.task.give.label', { target }),
  };
}

// The element draws as it is made, before any prop is set, with its default words, which the
// app's build leaves out (vite.app.config.ts: they are an empty object there). So the app's words
// are its defaults, from before the first element is made (it sets no `messages`).
Object.assign(TARGETS_MESSAGES, messages());

export function HomeView({ q: initial, folder, sessions }: { readonly q: string; readonly folder: string; readonly sessions: readonly WorkspaceTab[] }) {
  const { user } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  // A sign-in by Guacamole's encrypted JSON gives no task to an agent.
  const tasks = !isJsonSignIn(user);
  const [q, setQ] = useState(initial);
  // Recent is the top's: a folder's list is the folder's alone.
  // Whether the person has more targets than Recent holds (null until the first page says).
  const [many, setMany] = useState<boolean | null>(null);
  const recent = useRecentTargets(q !== '' || folder !== '' || many !== true);
  // The target Give a task chose last; `n` counts the presses, so the same one again is a new press.
  const [preset, setPreset] = useState<{ readonly target: string; readonly n: number } | null>(null);
  const give = (target: string) => setPreset((was) => ({ target, n: (was?.n ?? 0) + 1 }));
  // The person has no target at all (the first page of no search is empty).
  const [none, setNone] = useState(false);
  const marked = useRef(false);
  // Made once for each folder: a new source lists again. A folder's lists its targets and those of
  // the folders below it (`deep`), searched there too.
  const source = useMemo<TargetSource>(() => {
    const where = folder === '' ? {} : { group: folder, deep: true };
    return ({ q: text, cursor }) =>
      // The first page the task box's reads asked for as the page started, when they did: one page
      // asked for, not two (runs/choices.ts).
      ((folder === '' && text === '' && cursor === null ? takeEarlyTargets() : null) ??
        api.targetList({ ...where, ...(text === '' ? {} : { q: text }), ...(cursor === null ? {} : { cursor }) })).then(
        (page) => {
          if (!marked.current) {
            marked.current = true;
            performance.mark(HOME_READY_MARK);
          }
          if (folder === '' && text === '' && cursor === null) {
            setNone(page.items.length === 0);
            setMany(page.items.length > RECENT_FROM || page.next_cursor !== null);
          }
          noteTargets(page.items);
          return page;
        },
        (e: unknown) => {
          throw new Error(messageOf(e));
        },
      );
  }, [folder]);
  const link = useMemo(() => (target: { readonly name: string }) => href({ view: 'session', target: target.name }), []);

  const words = useMemo(
    () =>
      folder !== ''
        ? { search: t('home.search.folder'), empty: t('home.folder.empty') }
        : admin
          ? { empty: t('home.empty.admin') }
          : {},
    [admin, folder],
  );
  const folderLink = (path: string) => href({ view: 'home', q, folder: path });

  return (
    <>
      {tasks && <Chunk chunk={personViews} render={(m) => <m.HomeAgents preset={preset} sessions={sessions} />} />}
      <Checklist />
      <LiveNow quiet />
      <salsa-targets
        q={initial}
        source={source}
        link={link}
        messages={words}
        tasks={tasks}
        data-testid="app-targets-picker"
        onsalsa-search={(e) => {
          setQ(e.detail.q);
          history.replaceState(null, '', href({ view: 'home', q: e.detail.q, folder }));
        }}
        onsalsa-task={(e) => give(e.detail.target.name)}
      >
        <div slot="above">
          <HomeFolders path={folder} searching={q !== ''} link={folderLink} headed={recent !== null} />
          {recent !== null && <RecentTargets items={recent} {...(tasks ? { onTask: give } : {})} />}
        </div>
        {recent !== null && (
          <h2 slot="heading" id="app-all-title" data-testid="app-all-title" class="targets-title">
            {t('home.all.title')}
          </h2>
        )}
      </salsa-targets>
      {admin && none && q === '' && (
        <p class="home-add-target">
          <a class="ds-button primary" href={href({ view: 'admin-new', from: null })} data-testid="app-home-add-target">
            {t('home.add-target')}
          </a>
        </p>
      )}
    </>
  );
}
