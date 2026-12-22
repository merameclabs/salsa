// The runs view (`/app/runs`, the banner's Runs), in the person's views' chunk: a person's
// runs on every target, so that one person oversees several agents at once.
//
// - **Three lists, those that need the person first** (runs/model.ts): a run that waits for a
//   confirmation, whose agent asks for a person, or that is paused or held by the person; then the
//   runs at work; then the ended ones. Each is the server's order, newest first. They come from the
//   app's one poller (confirms/waiting.ts: the runs and the agents' sessions, every 2 s while the
//   page is visible), which the banner's Runs and the title count from too. The Ended list shows its
//   newest ten, and a button under them the rest, its
//   heading counting them all. The poller has the newest 50 ended runs (the server
//   reads a person's runs a page at a time, as far back as there are runs); with more, the heading
//   says so (`50+`), and once those are shown, Show older runs reads the next page (`run_list`'s
//   `ended_cursor`), and the next, to the oldest.
// - **Each run is a row** (runs/glance.ts): its status pill, its task (the person's
//   own words, as text) on one line, whole in its title and while the keyboard is in the row, how
//   long it has run or waited for the person, its targets with their kinds' icons and its
//   provider, its last step, and why it needs the person, or its state (a run whose agent waits
//   for the person's reply has **Reply** for its Steps, the agent panel where the reply is
//   written); an agent's request is Salsa's sentence and then the agent's words, as text.
// - **An answer reads as one**: a run whose agent answered in
//   words and waits shows the answer's first lines (the model's Markdown as plain text, runs/plain.ts),
//   and **Mark done** beside Reply ends it done, the answer its summary (`run_done`). An ended
//   run says why it ended (a failed run whose reason Salsa knows, whose it is to mend: its provider
//   is an admin's, under Agents, LLM providers), and shows
//   its summary's first lines: what it did, or why it ended. A row kept in place while the person
//   is on the lists says both on its one state line (a run that failed, used its budget or was
//   killed: why in words, then its summary), whole in its title, and its first lines while the
//   keyboard is in the row and on a phone, which have no pointer to read a title with. A held
//   action is said in plain words and in detail, with **Confirm** and **Decline** in place and
//   **Details** (its own page, with the screen it was held on); a call a grace hold holds is
//   counted down, with **Stop** and **Go now**. From it: **Watch** a desktop's run
//   (its session's tab, watching, where Take over, Hand back and Pause are), or
//   the terminal a terminal's runner opened for the person, **Steps**
//   (its target's tab, whose agent panel follows the newest run there), and **Stop** while it goes
//   on.
// - **New task** (the page header's main action, and the form under the lists: runs/new-run.tsx,
//   which home's task box draws too): a target, a provider (when there is more than one) and the task (`run_create`),
//   as the agent panel starts one beside a target; the new run is in the lists at once. **Also on**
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
//   task (the form's first field), then the lists, then the form. When the control that has the
//   focus goes (a Confirm answered, a Stop once the run ended), the focus goes to the row's task;
//   when the run is gone, to the list's heading.

import type { Approval, Run } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Icon } from '../ds/icon.tsx';
import { bot, monitor, plus, squareTerminal } from '../ds/icons.ts';
import { StatusPill } from '../ds/pill.tsx';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { ended, runWords } from '../workspace/agent-model.ts';
import { decideListed } from '../confirms/decide.ts';
import { GraceButtons, GraceCountdown } from '../confirms/grace.tsx';
import { decideLabel, detailText, plainText } from '../confirms/model.ts';
import { type Waiting, graceOfRun, onWaiting, refresh, refreshIfIdle, waiting } from '../confirms/waiting.ts';
import { type Layout, arrange, arrived, pillOf, targetsOf, timeOf, turnOf } from './glance.ts';
import { type Lists, type Row, endedWords, keptSummary, lists, needKey } from './model.ts';
import { plainOf } from './plain.ts';
import { EndedWhy, RunWords, markDone } from './words.tsx';
import { newTask } from './new-task.ts';
import { sessionsOf, watchOf } from './sessions.ts';
import { NewRun } from './new-run.tsx';

/** The lists' ids, in the page's order. */
const LISTS = ['needs', 'running', 'ended'] as const;
/** How many ended runs the Ended list shows until the person asks for the rest. */
const ENDED_SHOWN = 10;
type ListName = (typeof LISTS)[number];

export function RunsView() {
  const { user, signedOut: onSignedOut } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  const [read, setRead] = useState<Waiting>(waiting);
  const [busy, setBusy] = useState<string | null>(null);
  const [status, setStatus] = useState('');
  const [said, setSaid] = useState('');
  // The person is on the lists: the pointer moved over them, or the focus is in them.
  const [pointer, setPointer] = useState(false);
  const [focused, setFocused] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const layout = useRef<Layout | null>(null);
  // The runs started from this page's form: its status says so, so they aren't announced again.
  const started = useRef(new Set<string>());
  // The older ended runs read a page at a time, and the cursor of the next page.
  const [older, setOlder] = useState<{ readonly runs: readonly Run[]; readonly cursor: string | null } | null>(null);
  const [olderBusy, setOlderBusy] = useState(false);
  useEffect(() => {
    setRead(waiting());
    const off = onWaiting(setRead);
    refreshIfIdle();
    return off;
  }, []);
  const live: Lists | null = read.state === 'ready' ? lists(withOlder(read.runs, older?.runs ?? []), read.sessions) : null;
  // Older ended runs the server has that the page hasn't read yet.
  const olderCursor = older === null ? (read.state === 'ready' ? (read.endedCursor ?? null) : null) : older.cursor;
  const box = root.current;
  const hold = pointer || (focused && box !== null && box.contains(document.activeElement));
  // The older ended runs the person asked for go under the Ended list's, even while the rows hold
  // still (they move none of them), and aren't announced as new.
  const asked = new Set((older?.runs ?? []).map((r) => r.id));
  const shown = live === null ? null : withAsked(arrange(layout.current, live, hold), live, asked);
  const rows = new Map(live === null ? [] : [...live.needs, ...live.running, ...live.ended].map((r) => [r.run.id, r]));
  const approvals = new Map(read.state === 'ready' ? read.items.map((a) => [a.id, a]) : []);
  // Whether the focus is in the lists as this render begins: a control removed in its commit had it.
  useFocusFollows(root, shown, box !== null && box.contains(document.activeElement));
  useLayoutEffect(() => {
    if (shown === null) return;
    const came = arrived(layout.current, shown).filter((id) => !started.current.has(id) && !asked.has(id));
    layout.current = shown;
    const first = came.length === 0 ? undefined : rows.get(came[0] ?? '');
    if (first !== undefined) setSaid(came.length === 1 ? t('runs.arrived', { task: first.run.task, target: first.run.targets.join(', ') }) : t('runs.arrived.many', { count: came.length }));
  });

  const stop = (run: Run) => {
    setBusy(run.id);
    setStatus('');
    api.runStop(run.id).then(
      () => {
        setBusy(null);
        setStatus(t('runs.stopped', runWords(run)));
        refresh();
      },
      (e: unknown) => {
        setBusy(null);
        if (signedOut(e)) onSignedOut();
        else setStatus(messageOf(e));
        refresh();
      },
    );
  };

  /** Ends a run that waits with its answer, done. */
  const done = (run: Run) => {
    setBusy(run.id);
    setStatus('');
    markDone(run, (said) => {
      setBusy(null);
      if (said === null) onSignedOut();
      else setStatus(said);
    });
  };

  /** Confirms or declines a run's held action in place, as the Inbox does. */
  const decide = (run: Run, a: Approval, decision: 'confirm' | 'decline') => {
    setBusy(run.id);
    setStatus('');
    decideListed(a, decision, (said) => {
      setBusy(null);
      if (said === null) onSignedOut();
      else setStatus(said);
    });
  };

  /** Reads the next page of older ended runs; the ended runs the page has now are kept with them,
   * so that none is lost between the poller's newest and that page as newer runs end. */
  const readOlder = () => {
    if (olderCursor === null || olderBusy || read.state !== 'ready') return;
    const had = withOlder(read.runs.filter((r) => ended(r)), older?.runs ?? []);
    setOlderBusy(true);
    setStatus('');
    api.runList({ ended: true, cursor: olderCursor }).then(
      (page) => {
        setOlderBusy(false);
        setOlder({ runs: withOlder(had, page.items), cursor: page.next_cursor });
      },
      (e: unknown) => {
        setOlderBusy(false);
        if (signedOut(e)) onSignedOut();
        else setStatus(t('runs.ended.older.failed', { reason: messageOf(e) }));
      },
    );
  };

  // No runs at all (a run held in place is one still read: `arrange` keeps no other).
  const none = live !== null && rows.size === 0;
  const now = Date.now();
  return (
    <>
      <p class="view-text">{t('runs.text')}</p>
      <p role="status" class="admin-status" data-testid="app-runs-status">
        {status}
      </p>
      <p role="status" class="visually-hidden" data-testid="app-runs-said">
        {said}
      </p>
      <div
        ref={root}
        data-testid="app-runs-lists"
        onPointerMove={() => setPointer(true)}
        onPointerLeave={() => setPointer(false)}
        onFocusIn={() => setFocused(true)}
        onFocusOut={(e) => {
          const next = e.relatedTarget;
          if (!(next instanceof Node) || !e.currentTarget.contains(next)) setFocused(false);
        }}
      >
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
            action={
              <Button variant="primary" icon={plus} testId="app-runs-empty-new" onClick={newTask}>
                {t('runs.new.open')}
              </Button>
            }
          />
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
              onStop={stop}
              onDone={done}
              onDecide={decide}
              older={name === 'ended' && olderCursor !== null ? { busy: olderBusy, read: readOlder } : null}
            />
          ))}
      </div>
      <NewRun onStarted={(id) => started.current.add(id)} />
    </>
  );
}

const LIST_KEYS = {
  needs: { heading: 'runs.needs.title', empty: 'runs.needs.empty' },
  running: { heading: 'runs.running.title', empty: 'runs.running.empty' },
  ended: { heading: 'runs.ended.title', empty: 'runs.ended.empty' },
} as const;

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
  readonly onStop: (run: Run) => void;
  readonly onDone: (run: Run) => void;
  readonly onDecide: (run: Run, a: Approval, decision: 'confirm' | 'decline') => void;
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

function RunList({ name, count, atWork, rows: all, approvals, now, admin, busy, onStop, onDone, onDecide, older = null }: RunListProps) {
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
              <RunRow
                row={row}
                held={row.need?.kind === 'confirm' ? (approvals.get(row.need.approval) ?? null) : null}
                grace={ended(row.run) ? null : graceOfRun(approvals.values(), row.run.id)}
                kept={name !== 'ended' && ended(row.run)}
                now={now}
                admin={admin}
                busy={busy === row.run.id}
                onStop={onStop}
                onDone={onDone}
                onDecide={onDecide}
              />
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

interface RunRowProps {
  readonly row: Row;
  /** The confirmation it waits for, once read. */
  readonly held: Approval | null;
  /** The grace hold its call waits out: counted down, with Stop. */
  readonly grace: Approval | null;
  /** The run ended while the person was on the lists, and its row is kept in the list it was in
   * until they leave them: it says why it ended on its one state line (a run that ended unfinished
   * what its provider or its model said too, cut at the line's end, whole in its title) and grows
   * by no line under the pointer, so that nothing under it moves there. */
  readonly kept: boolean;
  readonly now: number;
  readonly admin: boolean;
  readonly busy: boolean;
  readonly onStop: (run: Run) => void;
  readonly onDone: (run: Run) => void;
  readonly onDecide: (run: Run, a: Approval, decision: 'confirm' | 'decline') => void;
}

function RunRow({ row, held, grace, kept, now, admin, busy, onStop, onDone, onDecide }: RunRowProps) {
  const { run, need } = row;
  const headingId = `app-run-${run.id}-task`;
  // A run over several targets lists each of its sessions, with its
  // Watch and its recording; a run on one has its one Watch.
  const several = run.targets.length > 1;
  const watch = several ? null : watchOf(run, row.session);
  const going = !ended(run);
  const words = runWords(run);
  const pill = pillOf(row);
  const time = timeOf(row, now);
  const turn = turnOf(run);
  const detail = held === null ? null : detailText(held);
  // A row kept in place says why its run ended in words (the link an admin mends a provider by is
  // the card's, once in Ended), then what its provider or its model said, on its one line.
  const keptWords = kept && need === null ? keptLine(run, admin) : null;
  return (
    <article class={`run-row${need === null ? '' : ' run-row-needs'}`} data-testid="app-runs-run" data-run={run.id} data-target={run.target} aria-labelledby={headingId}>
      <div class="run-row-head">
        <StatusPill tone={pill.tone} testId="app-runs-run-pill">
          {t(pill.key)}
        </StatusPill>
        <h3 id={headingId} class="run-task" tabIndex={-1} data-testid="app-runs-run-task" title={run.task}>
          {run.task}
        </h3>
        <time class="run-time" dateTime={time.from} data-testid="app-runs-run-time">
          {t(time.key, time.params)}
        </time>
      </div>
      <p class="run-meta" data-testid="app-runs-run-on">
        <span class="visually-hidden">{t('runs.on.short')} </span>
        {targetsOf(run).map((x, k) => (
          <span key={x.name} class="run-target" data-testid="app-runs-run-target" data-kind={x.kind ?? undefined}>
            {x.kind !== null && <Icon icon={x.kind === 'desktop' ? monitor : squareTerminal} />}
            {x.name}
            {k < run.targets.length - 1 ? ', ' : ' '}
          </span>
        ))}
        <span class="run-provider">{t('runs.with', { provider: run.provider, model: run.model })}</span>
      </p>
      {run.step !== null && (
        <p class="run-step" data-testid="app-runs-run-step" title={run.step.text}>
          {t('runs.step', { step: run.step.text })}
        </p>
      )}
      {turn !== null && (
        <p class="view-text run-line" data-testid="app-runs-run-turn">
          {t(turn.key, turn.params)}
        </p>
      )}
      {run.skill !== null && (
        <p class="view-text run-line" data-testid="app-runs-run-skill">
          {t('runs.skill', { name: run.skill.name, version: run.skill.version })}
        </p>
      )}
      {several && (
        <div class="view-text run-line" data-testid="app-runs-run-sessions">
          {t('runs.sessions')}
          <ul class="run-sessions">
            {sessionsOf(run, row.open).map((s) => (
              <li key={s.target} data-testid="app-runs-run-session" data-target={s.target}>
                {s.target}
                {s.watch !== null && (
                  <>
                    {' · '}
                    <a href={href({ view: 'join', session: s.watch.id, kind: s.watch.kind })} aria-label={t('runs.watch.label', runWords(run, s.target))} data-testid="app-runs-run-session-watch">
                      {t('runs.watch')}
                    </a>
                  </>
                )}
                {s.recording !== null && s.recording !== '' && (
                  <>
                    {' · '}
                    <a href={href({ view: 'recording', id: s.recording })} aria-label={t('runs.session.recording.label', { target: s.target })} data-testid="app-runs-run-session-recording">
                      {t('runs.session.recording')}
                    </a>
                  </>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
      <p class={`run-state${keptWords === null ? '' : ' run-state-kept'}`} title={keptWords ?? undefined} data-kept={keptWords === null ? undefined : ''} data-testid="app-runs-run-state">
        {need !== null ? t(needKey(need, run.kind)) : keptWords !== null ? keptWords : <EndedWhy run={run} admin={admin} testId="app-runs-run-why" />}
        {need?.kind === 'request' && (
          <>
            {' '}
            <span class="confirm-words">
              {t('lease.request.words')} <span data-testid="app-runs-run-request">{need.request.reason}</span>
            </span>
          </>
        )}
      </p>
      {need?.kind === 'reply' && run.answer !== null && <RunWords label={t('runs.said')} text={run.answer} testId="app-runs-run-said" />}
      {!kept && run.summary !== null && run.summary !== '' && <RunWords text={run.summary} testId="app-runs-run-summary" />}
      {held !== null && (
        <p class="run-held" data-testid="app-runs-run-held">
          <span class="confirm-label">{t('runs.held')}</span> <span data-testid="app-runs-run-held-what">{plainText(held)}</span>
          {detail !== null && (
            <>
              {' '}
              <code class="run-held-detail" title={detail} data-testid="app-runs-run-held-detail">
                {detail}
              </code>
            </>
          )}
        </p>
      )}
      {grace !== null && <GraceCountdown approval={grace} />}
      <div class="confirm-buttons">
        {grace !== null && <GraceButtons approval={grace} busy={busy} onDecide={(a, decision) => onDecide(run, a, decision)} task={run.task} />}
        {held !== null && (
          <>
            <Button variant="primary" busy={busy} testId="app-runs-run-confirm" label={decideLabel(held, 'confirm', run.task)} onClick={() => onDecide(run, held, 'confirm')}>
              {t('confirm.yes')}
            </Button>
            <Button busy={busy} testId="app-runs-run-decline" label={decideLabel(held, 'decline', run.task)} onClick={() => onDecide(run, held, 'decline')}>
              {t('confirm.no')}
            </Button>
          </>
        )}
        {need?.kind === 'confirm' && (
          <a class={`ds-button${held === null ? ' primary' : ''}`} href={href({ view: 'confirm', id: need.approval })} aria-label={t('runs.answer.label', words)} data-testid="app-runs-run-answer">
            {t('runs.answer')}
          </a>
        )}
        {watch !== null && (
          <a
            class={`ds-button${need !== null && need.kind !== 'confirm' ? ' primary' : ''}`}
            href={href({ view: 'join', session: watch.id, kind: watch.kind })}
            aria-label={t('runs.watch.label', words)}
            data-testid="app-runs-run-watch"
          >
            {t('runs.watch')}
          </a>
        )}
        <a
          class={`ds-button${need?.kind === 'reply' ? ' primary' : ''}`}
          href={href({ view: 'session', target: run.target, focus: 'agent', run: run.id })}
          aria-label={t(need?.kind === 'reply' ? 'runs.reply.label' : 'runs.open.label', words)}
          data-testid="app-runs-run-open"
        >
          {t(need?.kind === 'reply' ? 'runs.reply' : 'runs.open')}
        </a>
        {need?.kind === 'reply' && (
          <Button busy={busy} testId="app-runs-run-done" label={t('runs.done.label', words)} onClick={() => onDone(run)}>
            {t('runs.done')}
          </Button>
        )}
        {going && (
          <Button busy={busy} testId="app-runs-run-stop" label={t('runs.stop.label', words)} onClick={() => onStop(run)}>
            {t('runs.stop')}
          </Button>
        )}
      </div>
    </article>
  );
}

/** The state line of a row kept in place: why its run ended, in words (an admin's are the shorter:
 * who mends a provider is no news to them, and what it answered is, on a line cut at its end), and
 * for one that ended unfinished what its provider or its model said, as plain text. */
function keptLine(run: Run, admin: boolean): string {
  const why = endedWords(run, admin);
  const summary = keptSummary(run);
  return summary === null ? t(why.key, why.params) : `${t(why.key, why.params)} ${plainOf(summary).trim()}`;
}

/** When the control that has the focus goes from its run's row (its Stop once it ended, its
 * Confirm once answered), or the row moves to another list or goes, the focus follows: to the
 * same control in its new place, else the row's task; with the run gone, to the heading of the
 * list it was in. Removing a focused element moves the focus to the body with no event, so the
 * check runs after each render of new lists.
 *
 * It follows only when the focus was in the lists as the render began (`inside`): a render that
 * begins once the focus has left them (the person's Tab, click or Shift+Tab out, whose focusout
 * renders the view before the focus lands, while it is on the body) moves the rows the person left,
 * and a row that changed list meanwhile is a new element; following it would pull the focus back. */
function useFocusFollows(root: { readonly current: HTMLElement | null }, shown: Layout | null, inside: boolean): void {
  const last = useRef<{ readonly run: string; readonly control: string | null; readonly list: string | null; readonly element: HTMLElement } | null>(null);
  const note = () => {
    const box = root.current;
    const active = document.activeElement;
    if (box === null || !(active instanceof HTMLElement) || !box.contains(active)) {
      last.current = null;
      return;
    }
    const card = active.closest<HTMLElement>('[data-run]');
    if (card === null) {
      last.current = null;
      return;
    }
    last.current = { run: card.dataset['run'] ?? '', control: active.dataset['testid'] ?? null, list: card.closest('section')?.querySelector('h2')?.id ?? null, element: active };
  };
  useLayoutEffect(() => {
    document.addEventListener('focusin', note);
    return () => document.removeEventListener('focusin', note);
  }, []);
  useLayoutEffect(() => {
    const was = last.current;
    const box = root.current;
    // Only an element that had the focus as this render began, and that it removed, lost it.
    const lost = inside && (document.activeElement === null || document.activeElement === document.body) && was !== null && !was.element.isConnected;
    if (was !== null && box !== null && lost) {
      const card = box.querySelector<HTMLElement>(`[data-run="${CSS.escape(was.run)}"]`);
      const control = card === null || was.control === null ? null : card.querySelector<HTMLElement>(`[data-testid="${CSS.escape(was.control)}"]`);
      const next = control ?? card?.querySelector<HTMLElement>('h3') ?? (was.list === null ? null : document.getElementById(was.list));
      next?.focus();
    }
    note();
  }, [shown]);
}
