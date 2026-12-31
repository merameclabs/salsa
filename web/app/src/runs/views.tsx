// The runs view (`/app/runs`, the banner's Runs), in the person's views' chunk: a person's
// runs on every target, so that one person oversees several agents at once.
//
// - **Three lists, those that need the person first** (runs/model.ts): a run that waits for a
//   confirmation, whose agent asks for a person, or that is paused or held by the person; then the
//   runs at work; then the ended ones. Each is the server's order, newest first. They come from the
//   app's one poller (confirms/waiting.ts: the runs and the agents' sessions, as soon as one
//   changes while the page is visible), which the banner's Runs and the title count from too. The Ended list shows its
//   newest ten, and a button under them the rest, its
//   heading counting them all; a line over the lists says how many ended unfinished in the last
//   day and links to the last. The poller has the newest 50 ended runs (the server
//   reads a person's runs a page at a time, as far back as there are runs); with more, the heading
//   says so (`50+`), and once those are shown, Show older runs reads the next page (`run_list`'s
//   `ended_cursor`), and the next, to the oldest.
// - **Each run is a row** (runs/row.tsx, runs/glance.ts): its status pill, its task (the person's
//   own words, as text) on one line, whole in its title and while the keyboard is in the row, its
//   targets with their kinds' icons and how long it has run or waited for the person; under them
//   its last step, and why it needs the person, or what it came to (a run at work says no more
//   than its pill does; an ended run is its first line and one line of what it came to, the rest,
//   with its provider, shown once the person opens the row; a run whose agent waits
//   for the person's reply has the field for it, `ReplyBox`); an agent's request is Salsa's sentence and then the agent's words, as text.
// - **An answer reads as one**: a run whose agent answered in
//   words and waits shows the answer's first lines (the model's Markdown as plain text, runs/plain.ts),
//   and **That’s all: mark done** beside the reply's field ends it done, the answer its summary (`run_done`). An ended
//   run says why it ended (a failed run whose reason Salsa knows, whose it is to mend: its provider
//   is an admin's, under Agents, Model providers), and shows
//   its summary's first lines: what it did, or why it ended. A row kept in place while the person
//   is on the lists says both on its one state line (a run that failed, used its budget or was
//   killed: why in words, then its summary), whole in its title, and its first lines while the
//   keyboard is in the row and on a phone, which have no pointer to read a title with. A held
//   action is said in plain words and in detail, with **Confirm** and **Decline** in place and
//   **Details** (its own page, with the screen it was held on); a call a grace hold holds is
//   counted down, with **Stop** and **Run now**. From it: **Watch** a desktop's run
//   (its session's tab, watching, where Take over, Hand back and Pause are), or
//   the terminal a terminal's runner opened for the person, **Hand back** a session that is paused or
//   theirs, **Steps**
//   (its target's tab, whose agent panel follows the newest run there), and **Stop** while it goes
//   on, in two presses (Stop, then Stop the run or Cancel).
// - **New task** (the one-row form over the lists, which the page header's button leads to: runs/new-run.tsx,
//   which home's task box draws too): a target, a provider (when there is more than one) and the task (`run_create`),
//   as the agent panel starts one beside a target; the new run is in the lists at once. **Also on**, under More options,
//   adds other targets to the same task: the run has a session on each,
//   and its card lists them, each with its Watch while it is open and its recording.
// - **From a skill**: Skill offers the tasks the person taught Salsa (`skill_list`);
//   one chosen asks for each of its inputs, offers only its targets when it names some, and makes
//   the task optional (words added to its instructions). The run's card names the skill and its
//   version.
// - **Nothing moves under the person:** while the pointer moved over the lists or the focus is in
//   them, each row stays where it is (its words change in place) and a new run waits; once the
//   person is off them, each goes to its list, a new one at the top of its own, said in a live
//   region (unless this page's form started it). The headings count what is in each list now, as
//   the navigation does.
// - **The keyboard:** every control is a link or a button in the page's order, the header's New
//   task (the form's first field), then the form, then the lists. When the control that has the
//   focus goes (a Confirm answered, a Stop once the run ended), the focus goes to the row's task;
//   when the run is gone, to the list's heading.

import type { Approval, Run } from '@salsa/api';
import { useContext, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf } from '../api.ts';
import { type Answer, useAnswers, useWaiting } from '../confirms/decide.ts';
import { Button } from '../ds/button.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { bot } from '../ds/icons.ts';
import { type MessageKey, t } from '../messages/index.ts';
import { href, stepsHref } from '../routes.ts';
import { Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { ended } from '../workspace/agent-model.ts';
import type { Layout } from './glance.ts';
import { type Lists, type Row, lists, unfinishedOf } from './model.ts';
import { NewRun } from './new-run.tsx';
import { olderPage } from './older.ts';
import { RunRow, rowsOf, useStill } from './row.tsx';
import { useNow } from './words.tsx';

/** The lists' ids, in the page's order. */
const LISTS = ['needs', 'running', 'ended'] as const;
/** How many ended runs the Ended list shows until the person asks for the rest. */
const ENDED_SHOWN = 10;
type ListName = (typeof LISTS)[number];

export function RunsView() {
  const { user } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  const read = useWaiting();
  const [status, setStatus] = useState('');
  const [busy, answer] = useAnswers(setStatus);
  const [said, setSaid] = useState('');
  // The runs started from this page's form: its status says so, so they aren't announced again.
  const started = useRef(new Set<string>());
  // The older ended runs read a page at a time, and the cursor of the next page.
  const [older, setOlder] = useState<{ readonly runs: readonly Run[]; readonly cursor: string | null } | null>(null);
  const [olderBusy, setOlderBusy] = useState(false);
  const live: Lists | null = read.state === 'ready' ? lists(withOlder(read.runs, older?.runs ?? []), read.sessions) : null;
  // Older ended runs the server has that the page hasn't read yet.
  const olderCursor = older === null ? (read.state === 'ready' ? (read.endedCursor ?? null) : null) : older.cursor;
  const rows = rowsOf(live);
  const approvals = new Map(read.state === 'ready' ? read.items.map((a) => [a.id, a]) : []);
  // The older ended runs the person asked for go under the Ended list's, even while the rows hold
  // still (they move none of them), and aren't announced as new.
  const asked = new Set((older?.runs ?? []).map((r) => r.id));
  const { shown, hold, props } = useStill(
    live,
    () => false,
    (layout, live) => withAsked(layout, live, asked),
    (ids) => {
      const came = ids.filter((id) => !started.current.has(id) && !asked.has(id));
      const first = rows.get(came[0] ?? '');
      if (first !== undefined) setSaid(came.length === 1 ? t('runs.arrived', { task: first.run.task, target: first.run.targets.join(', ') }) : t('runs.arrived.many', { count: came.length }));
    },
  );

  /** Reads the next page of older ended runs; the ended runs the page has now are kept with them,
   * so that none is lost between the poller's newest and that page as newer runs end. */
  const readOlder = () => {
    if (olderCursor === null || olderBusy || read.state !== 'ready') return;
    const had = withOlder(read.runs.filter((r) => ended(r)), older?.runs ?? []);
    setOlderBusy(true);
    setStatus('');
    olderPage((query) => api.runList(query), olderCursor, new Set(had.map((r) => r.id))).then(
      (page) => {
        setOlderBusy(false);
        setOlder({ runs: withOlder(had, page.items), cursor: page.next_cursor });
      },
      (e: unknown) => {
        setOlderBusy(false);
        setStatus(t('runs.ended.older.failed', { reason: messageOf(e) }));
      },
    );
  };

  // The runs that ended unfinished of late, over the lists, where a person back at the page looks:
  // as they were while the person is on the lists, so that the line moves nothing under them.
  const unfinished = useRef<readonly Run[]>([]);
  if (live !== null && !hold) unfinished.current = unfinishedOf(live.ended.map((r) => r.run), Date.now());
  const last = unfinished.current[0];
  // Several of them failed for one cause, their provider: said once, over the lists.
  const cause = [...countBy(unfinished.current.filter((r) => r.state === 'failed' && r.ended_reason === 'provider').map((r) => r.provider))].sort((a, b) => b[1] - a[1]).find(([, n]) => n > 1);

  // No runs at all (a run held in place is one still read: `arrange` keeps no other).
  const none = live !== null && rows.size === 0;
  const now = useNow();
  return (
    <>
      <p role="status" class="admin-status" data-testid="app-runs-status">
        {status}
      </p>
      <p role="status" class="visually-hidden" data-testid="app-runs-said">
        {said}
      </p>
      <NewRun onStarted={(id) => started.current.add(id)} />
      <div {...props} data-testid="app-runs-lists">
        {read.state === 'loading' && <Loading />}
        {read.state === 'error' && (
          <p class="view-text" data-testid="app-runs-failed">
            {t('runs.failed')}
          </p>
        )}
        {none && (
          <EmptyState
            icon={bot}
            testId="app-runs-empty"
            text={t('runs.empty')}
            hint={t('runs.empty.hint')}
          />
        )}
        {last !== undefined && (
          <p class="runs-unfinished" data-testid="app-runs-unfinished">
            {t('runs.unfinished', { count: unfinished.current.length })}{' '}
            <a href={stepsHref(last)} data-testid="app-runs-unfinished-last">
              {last.task}
            </a>
            {cause !== undefined && (
              <>
                {'. '}
                <span data-testid="app-runs-unfinished-cause">{t('runs.unfinished.provider', { count: cause[1], provider: cause[0] })}</span>
                {admin && (
                  <>
                    {' '}
                    <a href={href({ view: 'admin-providers' })} data-testid="app-runs-unfinished-mend">
                      {t('runs.why.provider.open')}
                    </a>
                  </>
                )}
              </>
            )}
          </p>
        )}
        {!none &&
          shown !== null &&
          live !== null &&
          LISTS.map((name) => (
            <RunList
              key={name}
              name={name}
              count={live[name].length}
              atWork={live.running.length}
              rows={shown[name].flatMap((id) => rows.get(id) ?? [])}
              approvals={approvals}
              now={now}
              admin={admin}
              busy={busy}
              answer={answer}
              onSaid={setStatus}
              older={name === 'ended' && olderCursor !== null ? { busy: olderBusy, read: readOlder } : null}
            />
          ))}
      </div>
    </>
  );
}

/** How often each of `names` is among them. */
function countBy(names: readonly string[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const name of names) counts.set(name, (counts.get(name) ?? 0) + 1);
  return counts;
}

const LIST_KEYS = {
  needs: { heading: 'runs.needs.title', empty: 'runs.needs.empty' },
  running: { heading: 'runs.running.title', empty: 'runs.running.empty' },
  ended: { heading: 'runs.ended.title', empty: 'runs.ended.empty' },
} as const satisfies Record<string, Record<'heading' | 'empty', MessageKey>>;

interface RunListProps {
  readonly name: ListName;
  /** How many runs are in it now: what the navigation counts, whatever the rows held in place. */
  readonly count: number;
  /** How many runs are at work, for the empty first list. */
  readonly atWork: number;
  readonly rows: readonly Row[];
  readonly approvals: ReadonlyMap<string, Approval>;
  readonly now: number;
  /** The person is an admin: a failed run's provider is theirs to mend. */
  readonly admin: boolean;
  readonly busy: string | null;
  readonly answer: Answer;
  /** What a reply sent from its row came to. */
  readonly onSaid: (words: string) => void;
  /** The Ended list's older runs the server has that the page hasn't read: reading
   * them, and whether a read is on its way. Null when it has them all. */
  readonly older?: { readonly busy: boolean; readonly read: () => void } | null;
}

/** `layout`, with the ended runs of `live` that the person asked for (`asked`, the older pages')
 * and that it doesn't show yet under its Ended list, in their order. */
function withAsked(layout: Layout, live: Lists, asked: ReadonlySet<string>): Layout {
  if (asked.size === 0) return layout;
  const placed = new Set([...layout.needs, ...layout.running, ...layout.ended]);
  const more = live.ended.map((r) => r.run.id).filter((id) => asked.has(id) && !placed.has(id));
  return more.length === 0 ? layout : { ...layout, ended: [...layout.ended, ...more] };
}

/** `runs`, then those of `more` that aren't among them: the poller's runs and the older pages. */
function withOlder(runs: readonly Run[], more: readonly Run[]): readonly Run[] {
  if (more.length === 0) return runs;
  const ids = new Set(runs.map((r) => r.id));
  return [...runs, ...more.filter((r) => !ids.has(r.id))];
}

function RunList({ name, count, atWork, rows: all, approvals, now, admin, busy, answer, onSaid, older = null }: RunListProps) {
  const keys = LIST_KEYS[name];
  const heading = `app-runs-${name}-heading`;
  // The Ended list shows its newest few until the person asks for the rest (its heading counts them
  // all); then the focus goes to the first of those it adds, as the button that asked goes.
  const [whole, setWhole] = useState(false);
  const next = useRef<string | null>(null);
  const cut = name === 'ended' && !whole && all.length > ENDED_SHOWN;
  const rows = cut ? all.slice(0, ENDED_SHOWN) : all;
  // Show older runs asked for the next page: the focus goes to the first run it adds, once read.
  const firstOlder = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (next.current === null) return;
    document.getElementById(`app-run-${next.current}-task`)?.focus();
    next.current = null;
  }, [whole]);
  useLayoutEffect(() => {
    const at = firstOlder.current;
    if (at === null || all.length <= at) return;
    firstOlder.current = null;
    document.getElementById(`app-run-${all[at]?.run.id ?? ''}-task`)?.focus();
  }, [all.length]);
  return (
    <section class="inbox-section" data-testid={`app-runs-${name}`} aria-labelledby={heading}>
      <h2 id={heading} tabIndex={-1} data-testid={`app-runs-${name}-heading`}>
        {t(keys.heading)} <span class="runs-count">({count}{older !== null ? '+' : ''})</span>
      </h2>
      {rows.length === 0 && count > 0 ? null : rows.length === 0 ? (
        // A list whose runs are all kept in place in another (the person is on a card that moved)
        // says nothing, not that it has none beside its own count.
        <p class={name === 'needs' ? 'runs-calm' : 'view-text'} data-testid={`app-runs-${name}-empty`}>
          {t(keys.empty)}
          {name === 'needs' && atWork > 0 && (
            <>
              {' '}
              <span class="view-text" data-testid="app-runs-needs-at-work">
                {t('runs.needs.at-work', { count: atWork })}
              </span>
            </>
          )}
        </p>
      ) : (
        <ul class="run-list" data-testid={`app-runs-${name}-list`}>
          {rows.map((row) => (
            <li key={row.run.id}>
              <RunRow row={row} approvals={approvals} kept={name !== 'ended' && ended(row.run)} fold={name === 'ended'} now={now} admin={admin} busy={busy} answer={answer} onSaid={onSaid} />
            </li>
          ))}
        </ul>
      )}
      {cut && (
        <p class="runs-more">
          <Button
            testId="app-runs-ended-more"
            onClick={() => {
              next.current = all[ENDED_SHOWN]?.run.id ?? null;
              setWhole(true);
            }}
          >
            {t('runs.ended.more', { count: all.length - ENDED_SHOWN })}
          </Button>
        </p>
      )}
      {!cut && older !== null && (
        <p class="runs-more">
          <Button
            testId="app-runs-ended-older"
            busy={older.busy}
            onClick={() => {
              firstOlder.current = all.length;
              older.read();
            }}
          >
            {t('runs.ended.older')}
          </Button>
        </p>
      )}
    </section>
  );
}
