// Home's agents, in the person's views' chunk, loaded after home's entry: what needs the person, the
// task box (the one form that starts a run, runs/new-run.tsx, as the runs view has it) and what runs
// now, from the app's one poller (confirms/waiting.ts):
//
// - **Needs you**, first while something does: the first few runs that need them, each the row Runs
//   has (runs/row.tsx), answered in place and kept where it is while the person is on the rows; then
//   what an agent that is no run of theirs has held, as the Inbox's card. What an answer given here
//   did (Confirmed …) is said until something new needs them. What comes while they write a task
//   waits for them to stop, so that the box doesn't move under their words (the navigation counts it
//   at once).
// - **The task box**.
// - **Running now:** each run at work, a link to its steps, with how long it has taken no step once
//   that is a while, and each session open in this browser's workspace, a link to its tab.
// - **Ended unfinished**: the newest few runs that failed, used their budget or were killed in the
//   last day, or say they are done though their last change failed, each its row in Runs, which says why it ended; then how many more did, which Runs
//   lists.
// - **Done**: the runs of the last day that say they are, each a link to what came of it, with the
//   first lines of its agent's words: one that did the wrong thing often says so there.
// - **See all:** Runs, and the Inbox.
//
// While a run is at work or ended in the last day and nothing needs them, one line under the task
// box says so. With nothing to show at all (nothing needs them, runs or ended), none of it is
// there: the page is the task box and the targets, and Runs and the Inbox are in the navigation.

import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { ConfirmationCard } from '../confirms/card.tsx';
import { decideListed, useAnswers, useWaiting } from '../confirms/decide.ts';
import { t } from '../messages/index.ts';
import { href, stepsHref } from '../routes.ts';
import { stepOf } from '../runs/glance.ts';
import { type Row, doneOf, lists as listsOf, soonestFirst, unfinishedOf } from '../runs/model.ts';
import { NewRun, type NewRunProps } from '../runs/new-run.tsx';
import { RunRow, rowsOf, useStill } from '../runs/row.tsx';
import { RunWords, useNow } from '../runs/words.tsx';
import { hrefOf, type WorkspaceTab } from '../workspace/model.ts';
import { User } from './user.ts';

/** The most of what needs the person home shows: the rest are a See all away. */
export const NEEDS_SHOWN = 3;
/** The most runs that ended done home names. */
const DONE_SHOWN = 8;

export interface HomeAgentsProps {
  /** The target Give a task chose last. */
  readonly preset: NonNullable<NewRunProps['preset']> | null;
  /** The sessions open in this browser's workspace. */
  readonly sessions: readonly WorkspaceTab[];
}

/** Whether the person writes a task: the focus is in a field of its form that has words. */
function writing(): boolean {
  const active = document.activeElement;
  return (active instanceof HTMLTextAreaElement || active instanceof HTMLInputElement) && active.value !== '' && active.closest('.home-task') !== null;
}

export function HomeAgents({ preset, sessions }: HomeAgentsProps) {
  const { user } = useContext(User);
  const read = useWaiting();
  const now = useNow();
  const [status, setStatus] = useState('');
  const [busy, answer] = useAnswers(setStatus);
  const ready = read.state === 'ready' ? read : null;
  const lists = ready === null ? null : listsOf(ready.runs, ready.sessions);
  const approvals = ready?.items ?? [];
  const { shown, hold, props } = useStill(lists, writing, (layout) => ({ needs: layout.needs, running: [], ended: [] }), () => setStatus(''));
  // What waits for them and holds no run of theirs that waits: another agent's, or a grace hold.
  const cards = useRef<ReadonlySet<string>>(new Set());
  const others = approvals.filter((a) => !ready?.runs.some((r) => r.waiting === a.id) && (!hold || cards.current.has(a.id)));
  useEffect(() => {
    if (others.some((a) => !cards.current.has(a.id))) setStatus('');
    cards.current = new Set(others.map((a) => a.id));
  });
  const rows = rowsOf(lists);
  const waiting = new Map(approvals.map((a) => [a.id, a]));
  // What runs out first is first: home shows a few, and a confirmation about to expire is not
  // left behind a reply that waits as long as it takes.
  const needs = soonestFirst(shown?.needs.flatMap((id) => rows.get(id) ?? []) ?? [], (id) => waiting.get(id)?.expires_at);
  const more = Math.max(needs.length - NEEDS_SHOWN, 0) + Math.max(others.length - NEEDS_SHOWN, 0);
  // Once shown it stays while the person is on it, saying nothing needs them: the focus has its
  // heading to go to when the last of them goes.
  const was = useRef(false);
  const first = needs.length + others.length > 0 || status !== '' || (hold && was.current);
  useEffect(() => {
    was.current = first;
  });
  const running = lists?.running ?? [];
  const ended = ready === null ? [] : unfinishedOf(ready.runs, now).filter((r) => !shown?.needs.includes(r.id));
  const unfinished = ended.slice(0, NEEDS_SHOWN).flatMap((r) => rows.get(r.id) ?? []);
  const done = ready === null ? [] : doneOf(ready.runs, now).filter((r) => !shown?.needs.includes(r.id));
  const quiet = done.length === 0 && running.length === 0 && sessions.length === 0 && unfinished.length === 0;
  const list = (of: readonly Row[], testId: string) => (
    <ul class="run-list" data-testid={testId}>
      {of.map((row) => (
        <li key={row.run.id}>
          <RunRow row={row} approvals={waiting} kept={testId === 'app-home-needs' && row.run.ended_at !== null} now={now} admin={user.state === 'ready' && user.me.admin} busy={busy} answer={answer} onSaid={setStatus} />
        </li>
      ))}
    </ul>
  );
  const calm = ready !== null && needs.length + others.length === 0 && (
    <p class="view-text" data-testid="app-home-needs-empty">
      {t(ready.runs.length === 0 ? 'home.now.first' : 'home.now.empty')}
    </p>
  );
  return (
    <>
      <div class="home-first" {...props}>
        {first && (
          <section class="home-needs" data-testid="app-home-now" aria-labelledby="app-home-now-heading">
            <h2 id="app-home-now-heading" tabIndex={-1}>
              {t('home.now.title')}
            </h2>
            <p role="status" class="admin-status" data-testid="app-home-now-status">
              {status}
            </p>
            {calm}
            {needs.length > 0 && list(needs.slice(0, NEEDS_SHOWN), 'app-home-needs')}
            {others.length > 0 && (
              <ul class="confirm-list">
                {others.slice(0, NEEDS_SHOWN).map((a) => (
                  <li key={a.id}>
                    <ConfirmationCard approval={a} busy={busy === a.id} onDecide={(a, decision) => answer(a.id, (said) => decideListed(a, decision, said))} />
                  </li>
                ))}
              </ul>
            )}
            {more > 0 && (
              <a href={href({ view: 'runs' })} data-testid="app-home-needs-more">
                {t('home.see.runs.more', { count: more })}
              </a>
            )}
          </section>
        )}
      </div>
      <NewRun place="home" preset={preset} />
      {(!quiet || first || read.state === 'error') && (
        <section class="home-now" data-testid="app-home-at-work" aria-label={t('home.running.title')}>
          {read.state === 'error' && (
            <p class="view-text" data-testid="app-home-now-failed">
              {t('runs.failed')}
            </p>
          )}
          {!first && calm}
          {(running.length > 0 || sessions.length > 0) && (
            <div data-testid="app-home-running">
              <h3 class="home-now-sub">{t('home.running.title')}</h3>
              <ul class="home-running">
                {running.map((row) => {
                  const { run } = row;
                  const step = stepOf(row, now, false);
                  return (
                    <li key={run.id} data-testid="app-home-run" data-run={run.id} data-target={run.target}>
                      <a href={stepsHref(run)} class="home-run-task" data-testid="app-home-run-link">
                        {run.task}
                      </a>{' '}
                      <span class="home-muted">{t('home.run.on', { target: run.targets.join(', ') })}</span>
                      {step?.still && (
                        <p class="run-step run-still" title={run.step?.text} data-testid="app-home-run-still">
                          {t(step.key, step.params)}
                        </p>
                      )}
                    </li>
                  );
                })}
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
              {list(unfinished, 'app-home-unfinished-list')}
              {ended.length > unfinished.length && (
                // In words: See all runs is the next link.
                <p class="home-muted home-unfinished-more" data-testid="app-home-unfinished-more">
                  {t('home.unfinished.more', { count: ended.length - unfinished.length })}
                </p>
              )}
            </div>
          )}
          {done.length > 0 && (
            <div data-testid="app-home-done">
              <h3 class="home-now-sub">{t('runs.pill.done')}</h3>
              <ul class="home-running">
                {done.slice(0, DONE_SHOWN).map((run) => (
                  <li key={run.id} data-run={run.id} data-target={run.target}>
                    <a href={stepsHref(run)} class="home-run-task" data-testid="app-home-done-link">
                      {run.task}
                    </a>{' '}
                    <span class="home-muted">{t('home.run.on', { target: run.targets.join(', ') })}</span>
                    {run.summary !== null && <RunWords text={run.summary} testId="app-home-done-says" />}
                  </li>
                ))}
              </ul>
            </div>
          )}
          <p class="home-see-all">
            <a href={href({ view: 'runs' })} data-testid="app-home-see-runs">
              {t('home.see.runs')}
            </a>
            <a href={href({ view: 'inbox' })} data-testid="app-home-see-inbox">
              {t('home.see.inbox')}
            </a>
          </p>
        </section>
      )}
    </>
  );
}
