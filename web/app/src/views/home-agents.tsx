// Home's agents, in the person's views' chunk, loaded after home's entry: the task box (the one form
// that starts a run, runs/new-run.tsx, as the runs view has it) and, under it, what needs the person
// and what runs now, from the app's one poller (confirms/waiting.ts):
//
// - **Needs you:** the first few of what waits for them, newest first: each pending confirmation as
//   the inbox draws it, with Confirm and Decline in place, then each run that needs them for another
//   reason (a reply, an agent's request, paused, held), with the one action that answers it. A run
//   whose agent answered in words shows the answer's first lines, and **Mark done** beside Reply
//   ends it done.
// - **Running now:** each run at work, a link to its steps, and each session open in this browser's
//   workspace, a link to its tab.
// - **Ended unfinished**: the newest few runs that failed,
//   used their budget or were killed in the last day, each a link to its steps, with why it ended
//   (whose a failed run's reason is to mend: its provider is an admin's; the link to mend it is on
//   its Runs card) and its summary's first lines (what the provider answered); then how many more
//   did, which Runs lists.
// - **See all:** Runs, and the Inbox.
//
// What an answer given here did (Confirmed …) is said until something new needs them.
//
// When nothing needs them it is one line, and for a person with no target (who has no task box) it
// isn't there at all while nothing needs them or runs. A confirmation of a run says the run's task
// above it, the person's own words, as text. When the focused item goes (a confirmation answered here or elsewhere),
// the focus goes to the item now in its place, else the box's heading.

import type { Approval, Run } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { ConfirmationCard } from '../confirms/card.tsx';
import { decideListed } from '../confirms/decide.ts';
import { type Waiting, onWaiting, refreshIfIdle, waiting } from '../confirms/waiting.ts';
import { Button } from '../ds/button.tsx';
import { useFocusKept } from '../ds/focus-kept.ts';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { type Row, arrived, lists, needKey, neededKey, needsOf, unfinishedOf, waitedFrom } from '../runs/model.ts';
import { NewRun, type NewRunProps } from '../runs/new-run.tsx';
import { watchOf } from '../runs/sessions.ts';
import { when } from '../when.ts';
import { EndedWhy, RunWords, markDone } from '../runs/words.tsx';
import { hrefOf, type WorkspaceTab } from '../workspace/model.ts';
import { User } from './user.ts';
import { runWords } from '../workspace/agent-model.ts';

/** The most of what needs the person home shows: the rest are a See all away. */
export const NEEDS_SHOWN = 3;

export interface HomeAgentsProps {
  /** The target Give a task chose last. */
  readonly preset: NonNullable<NewRunProps['preset']> | null;
  /** The sessions open in this browser's workspace. */
  readonly sessions: readonly WorkspaceTab[];
  /** The person has no target. */
  readonly none: boolean;
}

export function HomeAgents({ preset, sessions, none }: HomeAgentsProps) {
  return (
    <>
      <NewRun place="home" preset={preset} />
      <Now sessions={sessions} none={none} />
    </>
  );
}

function Now({ sessions, none }: { readonly sessions: readonly WorkspaceTab[]; readonly none: boolean }) {
  const { signedOut: onSignedOut } = useContext(User);
  const [read, setRead] = useState<Waiting>(waiting);
  const [busy, setBusy] = useState<string | null>(null);
  const [status, setStatus] = useState('');
  const section = useRef<HTMLElement>(null);
  // What Needs you listed when the status was last said (an answer's outcome): once something new
  // is listed, the status is old news above it, and goes.
  const listed = useRef<ReadonlySet<string>>(new Set());
  const saidOver = useRef<ReadonlySet<string> | null>(null);
  // Asked as the box is placed, not after its first frame.
  useLayoutEffect(() => {
    setRead(waiting());
    const off = onWaiting(setRead);
    refreshIfIdle();
    return off;
  }, []);
  useFocusKept(
    {
      root: () => section.current,
      item: '[data-testid="app-confirm"], [data-testid="app-home-need"]',
      control: '[data-testid="app-confirm-yes"], [data-testid="app-home-need-act"], [data-testid="app-home-need-done"]',
      fallback: 'app-home-now-heading',
    },
    [read],
  );

  const onDecide = (a: Approval, decision: 'confirm' | 'decline') => {
    setBusy(a.id);
    setStatus('');
    decideListed(a, decision, (said) => {
      setBusy(null);
      if (said === null) onSignedOut();
      else {
        saidOver.current = listed.current;
        setStatus(said);
      }
    });
  };

  const onDone = (run: Run) => {
    setBusy(run.id);
    setStatus('');
    markDone(run, (said) => {
      setBusy(null);
      if (said === null) onSignedOut();
      else {
        saidOver.current = listed.current;
        setStatus(said);
      }
    });
  };

  const ready = read.state === 'ready' ? read : null;
  const needs = ready === null ? [] : needsOf(ready);
  listed.current = new Set(needs.map(neededKey));
  useEffect(() => {
    if (saidOver.current === null || !arrived(saidOver.current, needs)) return;
    saidOver.current = null;
    setStatus('');
  }, [read]);
  const running = ready === null ? [] : lists(ready.runs, ready.sessions).running;
  const shown = needs.slice(0, NEEDS_SHOWN);
  const ended = ready === null ? [] : unfinishedOf(ready.runs, Date.now());
  const unfinished = ended.slice(0, NEEDS_SHOWN);
  const quiet = needs.length === 0 && running.length === 0 && sessions.length === 0 && unfinished.length === 0;
  if (none && quiet && status === '') return null;
  return (
    <section class={`home-now${quiet ? ' quiet' : ''}`} data-testid="app-home-now" aria-labelledby="app-home-now-heading" ref={section}>
      <h2 id="app-home-now-heading" tabIndex={-1}>
        {t('home.now.title')}
      </h2>
      <p role="status" class="admin-status" data-testid="app-home-now-status">
        {status}
      </p>
      {read.state === 'error' && (
        <p class="view-text" data-testid="app-home-now-failed">
          {t('runs.failed')}
        </p>
      )}
      {ready !== null && needs.length === 0 && (
        <p class="view-text" data-testid="app-home-needs-empty">
          {t(ready.runs.length === 0 ? 'home.now.first' : 'home.now.empty')}
        </p>
      )}
      {shown.length > 0 && (
        <ul class="confirm-list" data-testid="app-home-needs">
          {shown.map((need) =>
            need.kind === 'confirm' ? (
              <li key={need.approval.id}>
                {need.task !== null && (
                  <p class="home-need-task" data-testid="app-home-need-task">
                    {t('home.need.task', { task: need.task })}
                  </p>
                )}
                <ConfirmationCard approval={need.approval} busy={busy === need.approval.id} onDecide={onDecide} named={need.task} since={need.since} />
              </li>
            ) : (
              <li key={need.row.run.id}>
                <RunNeed row={need.row} busy={busy === need.row.run.id} onDone={onDone} />
              </li>
            ),
          )}
        </ul>
      )}
      {(running.length > 0 || sessions.length > 0) && (
        <div data-testid="app-home-running">
          <h3 class="home-now-sub">{t('home.running.title')}</h3>
          <ul class="home-running">
            {running.map(({ run }) => (
              <li key={run.id} data-testid="app-home-run" data-run={run.id} data-target={run.target}>
                <a href={href({ view: 'session', target: run.target, focus: 'agent', run: run.id })} class="home-run-task" data-testid="app-home-run-link">
                  {run.task}
                </a>{' '}
                <span class="home-muted">{t('home.run.on', { target: run.targets.join(', ') })}</span>
              </li>
            ))}
            {sessions.map((tab) => (
              <li key={tab.key} data-testid="app-home-session">
                <a href={hrefOf(tab)} data-testid="app-home-session-link">
                  {tab.joined?.target ?? tab.name}
                </a>{' '}
                <span class="home-muted">{t('home.session')}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
      {unfinished.length > 0 && (
        <div data-testid="app-home-unfinished">
          <h3 class="home-now-sub">{t('home.unfinished.title')}</h3>
          <ul class="home-running">
            {unfinished.map((run) => (
              <li key={run.id} class="home-unfinished" data-testid="app-home-unfinished-run" data-run={run.id} data-target={run.target}>
                <a href={href({ view: 'session', target: run.target, focus: 'agent', run: run.id })} class="home-run-task" data-testid="app-home-unfinished-link">
                  {run.task}
                </a>{' '}
                <span class="home-muted">{t('home.run.on', { target: run.targets.join(', ') })}</span>
                <p class="home-unfinished-why" data-testid="app-home-unfinished-why">
                  {/* The sentence that says who mends it, with no link: Runs' card has an admin's. */}
                  <EndedWhy run={run} admin={false} testId="app-home-unfinished-why" />
                </p>
                {run.summary !== null && run.summary !== '' && <RunWords text={run.summary} testId="app-home-unfinished-summary" />}
              </li>
            ))}
          </ul>
          {ended.length > unfinished.length && (
            // In words: See all runs is the next link.
            <p class="home-muted home-unfinished-more" data-testid="app-home-unfinished-more">
              {t('home.unfinished.more', { count: ended.length - unfinished.length })}
            </p>
          )}
        </div>
      )}
      <p class="home-see-all">
        <a href={href({ view: 'runs' })} data-testid="app-home-see-runs">
          {needs.length > shown.length ? t('home.see.runs.more', { count: needs.length - shown.length }) : t('home.see.runs')}
        </a>
        <a href={href({ view: 'inbox' })} data-testid="app-home-see-inbox">
          {t('home.see.inbox')}
        </a>
      </p>
    </section>
  );
}

/** A run that needs the person for a reason other than a confirmation shown here: why, and the one
 * action that answers it (Reply in its steps, Watch its session, else its steps). */
function RunNeed({ row, busy, onDone }: { readonly row: Row; readonly busy: boolean; readonly onDone: (run: Run) => void }) {
  const { run, need } = row;
  if (need === null) return null;
  const watch = need.kind === 'reply' ? null : watchOf(run, row.session);
  const words = runWords(run);
  const act =
    need.kind === 'confirm'
      ? { href: href({ view: 'confirm', id: need.approval }), text: t('runs.answer'), label: t('runs.answer.label', words) }
      : watch !== null
        ? { href: href({ view: 'join', session: watch.id, kind: watch.kind }), text: t('runs.watch'), label: t('runs.watch.label', words) }
        : {
            href: href({ view: 'session', target: run.target, focus: 'agent', run: run.id }),
            text: t(need.kind === 'reply' ? 'runs.reply' : 'runs.open'),
            label: t(need.kind === 'reply' ? 'runs.reply.label' : 'runs.open.label', words),
          };
  const headingId = `app-home-need-${run.id}`;
  const since = waitedFrom(row);
  return (
    <article class="confirm-card run-card run-card-needs" data-testid="app-home-need" data-run={run.id} aria-labelledby={headingId}>
      <h3 id={headingId} class="run-task" title={run.task}>
        {run.task}
      </h3>
      <p class="run-state" data-testid="app-home-need-why">
        {t(needKey(need, run.kind))}
        {need.kind === 'request' && (
          <>
            {' '}
            <span class="confirm-words">
              {t('lease.request.words')} <span data-testid="app-home-need-request">{need.request.reason}</span>
            </span>
          </>
        )}
      </p>
      <p class="run-state home-muted">
        {t('home.need.on', { target: run.targets.join(', ') })}
        {since !== null && (
          <>
            {' · '}
            <time dateTime={since} data-testid="app-home-need-since">
              {t('runs.waiting.since', { when: when(since) })}
            </time>
          </>
        )}
      </p>
      {need.kind === 'reply' && run.answer !== null && <RunWords label={t('runs.said')} text={run.answer} testId="app-home-need-said" />}
      <div class="confirm-buttons">
        <a class="ds-button primary" href={act.href} aria-label={act.label} data-testid="app-home-need-act">
          {act.text}
        </a>
        {need.kind === 'reply' && (
          <Button busy={busy} testId="app-home-need-done" label={t('runs.done.label', words)} onClick={() => onDone(run)}>
            {t('runs.done')}
          </Button>
        )}
      </div>
    </article>
  );
}
