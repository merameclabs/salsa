// A run's row, as the Runs view's lists and home's Needs you draw it (what it says and offers is
// in views.tsx's head), and what keeps the rows still while the person is on them.

import type { Approval, Run } from '@salsa/api';
import type { ComponentChildren } from 'preact';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';

import { type Answer, decideListed } from '../confirms/decide.ts';
import { GraceButtons, GraceCountdown } from '../confirms/grace.tsx';
import { graceOfRun, sessionSays } from '../confirms/waiting.ts';
import { Button } from '../ds/button.tsx';
import { Icon } from '../ds/icon.tsx';
import { chevronDown, monitor, squareTerminal } from '../ds/icons.ts';
import { StatusPill } from '../ds/pill.tsx';
import { t } from '../messages/index.ts';
import { href, stepsHref } from '../routes.ts';
import { improveAfter } from '../skills/handoff.ts';
import { ago, when } from '../when.ts';
import { ended, runWords, stateKey } from '../workspace/agent-model.ts';
import { type Layout, arrange, arrived, checkOf, pillOf, stepOf, targetsOf, timeOf, turnOf } from './glance.ts';
import { type Lists, type Row, endedWords, keptSummary, needKey } from './model.ts';
import { plainOf } from './plain.ts';
import { sessionsOf, watchOf } from './sessions.ts';
import { EndedWhy, HeldButtons, HeldLine, LapsedLine, ReplyBox, RunWords, handBack, markDone, stopRun } from './words.tsx';

/** Where the rows of `live` stand (`arrange`), and the props of the element `root` that holds them:
 * while the pointer moved over it, the focus is in it or `busy` says so, each row stays where it is.
 * `also` adds to what is shown; `onCame` hears the runs shown that weren't. The focus follows its row. */
export function useStill(
  live: Lists | null,
  busy: () => boolean,
  also: (shown: Layout, live: Lists) => Layout,
  onCame: (ids: readonly string[]) => void,
) {
  // The person is on the lists: the pointer moved over them, or the focus is in them.
  const [pointer, setPointer] = useState(false);
  const [focused, setFocused] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const layout = useRef<Layout | null>(null);
  const inside = root.current?.contains(document.activeElement) ?? false;
  const hold = pointer || (focused && inside) || busy();
  const shown = live === null ? null : also(arrange(layout.current, live, hold), live);
  // Whether the focus is in the lists as this render begins: a control removed in its commit had it.
  useFocusFollows(root, shown, inside);
  useLayoutEffect(() => {
    if (shown === null) return;
    const came = arrived(layout.current, shown);
    layout.current = shown;
    if (came.length > 0) onCame(came);
  });
  const props = {
    ref: root,
    onPointerMove: () => setPointer(true),
    onPointerLeave: () => setPointer(false),
    onFocusIn: () => setFocused(true),
    onFocusOut: (e: FocusEvent) => {
      const next = e.relatedTarget;
      if (!(next instanceof Node) || !root.current?.contains(next)) setFocused(false);
    },
  };
  return { shown, hold, props };
}

/** The rows of `live`, by their run's id. */
export function rowsOf(live: Lists | null): ReadonlyMap<string, Row> {
  return new Map(live === null ? [] : [...live.needs, ...live.running, ...live.ended].map((r) => [r.run.id, r]));
}

export interface RunRowProps {
  readonly row: Row;
  readonly approvals: ReadonlyMap<string, Approval>;
  /** The run ended while the person was on the lists, and its row is kept in the list it was in
   * until they leave them: it says why it ended on its one state line (a run that ended unfinished
   * what its provider or its model said too, cut at the line's end, whole in its title) and grows
   * by no line under the pointer, so that nothing under it moves there. */
  readonly kept: boolean;
  readonly now: number;
  /** The person is an admin: a failed run's provider is theirs to mend. */
  readonly admin: boolean;
  /** The Runs view's Ended list: an ended run is its first line and one line of what it came to,
   * until the person opens the row. */
  readonly fold?: boolean;
  /** The run whose answer is on its way. */
  readonly busy: string | null;
  readonly answer: Answer;
  /** What a reply sent from its row came to. */
  readonly onSaid: (words: string) => void;
}

export function RunRow({ row, approvals, kept, fold = false, now, admin, busy: answering, answer, onSaid }: RunRowProps) {
  const { run, need } = row;
  const busy = answering === run.id;
  // An ended run is one line in the Ended list, with what it came to on a second, cut at its end:
  // the rest (why in whole, its last step, how long it ran, its provider, its sessions) shows once
  // the person opens the row.
  const [open, setOpen] = useState(false);
  // Stop was pressed once: its second press stops the run.
  const [stopping, setStopping] = useState(false);
  const folds = fold && !kept && need === null && ended(run);
  const closed = folds && !open;
  // The confirmation it waits for, once read; and the grace hold its call waits out, counted down.
  const held = need?.kind === 'confirm' ? (approvals.get(need.approval) ?? null) : null;
  const grace = ended(run) ? null : graceOfRun(approvals.values(), run.id);
  // The session the person hands back: the one that is paused, or theirs.
  const theirs = need?.kind === 'paused' || need?.kind === 'person' ? row.open.find((s) => s.lease.state === need.kind) : undefined;
  const headingId = `app-run-${run.id}-task`;
  // A run over several targets lists each of its sessions, with its
  // Watch and its recording; a run on one has its one Watch.
  const several = run.targets.length > 1;
  const watch = several ? null : watchOf(run, row.session);
  const going = !ended(run);
  const words = runWords(run);
  const pill = pillOf(row);
  const time = timeOf(row, now);
  // A run that ended at once ran no time worth showing.
  const timeClass = `run-time${time.key === 'runs.time.ran.brief' ? ' visually-hidden' : ''}`;
  const turn = turnOf(run);
  const check = checkOf(run, now);
  const step = stepOf(row, now, kept);
  // A row kept in place says why its run ended in words (the link an admin mends a provider by is
  // the card's, once in Ended), then what its provider or its model said, on its one line.
  const keptWords = kept && need === null ? keptLine(run, admin) : null;
  // The held action, or the answer with the field under it, shows what it waits for: the sentence
  // that says so is a screen reader's.
  // So is Done, or Unfinished, which its pill says too, once in Ended.
  // And Working… or Starting…, which says no more than the pill of a run at work: its last step
  // has that line, and a row kept in place says there why its run ended, without growing.
  const atWork = need === null && keptWords === null && (stateKey(run) === 'agent.state.running' || run.state === 'starting');
  // And a folded row's state when it has only its pill's word and a summary that says more.
  const plain = folds && endedWords(run, admin).key === stateKey(run) && run.summary !== null && run.summary !== '';
  const told = plain || atWork || held !== null || run.lapsed != null || (need === null ? !kept && run.state === 'done' : need.kind === 'reply' && run.answer !== null);
  // Where it runs: on the row's first line, after its task.
  const on = (
    <p class="run-meta run-on" data-testid="app-runs-run-on">
      <span class="visually-hidden">{t('runs.on.short')} </span>
      {targetsOf(run).map((x, k) => (
        <span key={x.name} class="run-target" data-testid="app-runs-run-target" data-kind={x.kind ?? undefined}>
          {x.kind !== null && <Icon icon={x.kind === 'desktop' ? monitor : squareTerminal} />}
          {x.name}
          {k < run.targets.length - 1 ? ', ' : ''}
        </span>
      ))}
    </p>
  );
  // What it did last and the model it runs with, on one quiet line: under why it needs the person,
  // for one that does.
  // A row kept in place says why its run ended on that line, in its place; a done run, whose
  // summary says what it did, has neither to show.
  const quiet = keptWords !== null;
  const where = (
    <div class={`run-where${quiet ? ' visually-hidden' : ''}`} hidden={closed}>
      {step !== null && (
        <p class={`run-step${step.still ? ' run-still' : ''}`} data-testid="app-runs-run-step" title={run.step?.text}>
          {t(step.key, step.params)}
        </p>
      )}
      {folds && (
        <time class={timeClass} dateTime={time.from} data-testid="app-runs-run-time">
          {t(time.key, time.params)}
        </time>
      )}
      {/* Its provider is no news on a row: with the rest of an ended run's, once opened. */}
      <p class={`run-meta run-provider${folds ? '' : ' visually-hidden'}`} data-testid="app-runs-run-with">
        {t('runs.with', { provider: run.provider, model: run.model })}
      </p>
    </div>
  );
  // And, for some, what else there is to say of it: a line each.
  const more = (
    <>
      {check !== null && (
        <p class={`view-text run-line${check.blind ? ' run-still' : ''}`} data-testid="app-runs-run-check">
          {t(check.key, check.params)}
        </p>
      )}
      {turn !== null && (
        <p class="view-text run-line" data-testid="app-runs-run-turn">
          {t(turn.key, turn.params)}
        </p>
      )}
      {run.skill !== null && (
        <p class="view-text run-line" hidden={closed} data-testid="app-runs-run-skill">
          {t('runs.skill', { name: run.skill.name, version: run.skill.version })}
        </p>
      )}
      {several && (
        <div class="view-text run-line" hidden={closed} data-testid="app-runs-run-sessions">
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
                    <a href={href({ view: 'recording', id: s.recording, run: run.id })} aria-label={t('runs.session.recording.label', { target: s.target })} data-testid="app-runs-run-session-recording">
                      {t('runs.session.recording')}
                    </a>
                  </>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
    </>
  );
  return (
    <article class={`run-row${need === null ? '' : ' run-row-needs'}${folds ? ' run-row-ended' : ''}${folds && open ? ' run-row-open' : ''}`} data-testid="app-runs-run" data-run={run.id} data-target={run.target} aria-labelledby={headingId}>
      <div class="run-row-head">
        <StatusPill tone={pill.tone} testId="app-runs-run-pill">
          {t(pill.key)}
        </StatusPill>
        <h3 id={headingId} class="run-task" tabIndex={-1} data-testid="app-runs-run-task" title={run.task}>
          {run.task}
        </h3>
        {on}
        {run.ended_at !== null && (
          <time class="run-time" dateTime={run.ended_at} title={when(run.ended_at)} data-testid="app-runs-run-ended">
            {now - Date.parse(run.ended_at) < 10_000 ? t('runs.time.ended.now') : t('runs.time.ended', { ago: ago(run.ended_at, now) })}
          </time>
        )}
        {!folds && (
          <time class={timeClass} dateTime={time.from} data-testid="app-runs-run-time">
            {t(time.key, time.params)}
          </time>
        )}
      </div>
      <Came fold={folds} id={`app-run-${run.id}-came`}>
        <p class={`run-state${keptWords === null ? '' : ' run-state-kept'}${told ? ' visually-hidden' : ''}`} title={keptWords ?? undefined} data-kept={keptWords === null ? undefined : ''} data-testid="app-runs-run-state">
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
        {/* An older server's run has none, and doesn't say so. */}
        {!kept && run.failed_step != null && (
          <p class="view-text run-line run-step" title={run.failed_step.text}>
            <a href={stepsHref(run, run.failed_step.target, run.failed_step.at)} data-testid="app-runs-run-failed-step">
              {failedLine(run.failed_step)}
            </a>
          </p>
        )}
      </Came>
      {need === null && (
        <>
          {where}
          {more}
        </>
      )}
      {(held ?? grace) !== null && <HeldLine approval={(held ?? grace)!} now={now} />}
      <LapsedLine run={run} now={now} />
      {grace !== null && <GraceCountdown approval={grace} />}
      {need?.kind === 'reply' && (
        <ReplyBox
          run={run}
          said={onSaid}
          beside={
            <Button busy={busy} testId="app-runs-run-done" label={t('runs.done.label', words)} onClick={() => answer(run.id, (said) => markDone(run, said))}>
              {t('runs.done')}
            </Button>
          }
        />
      )}
      {need !== null && (
        <>
          {more}
          {where}
        </>
      )}
      {!going && run.skill?.corrected === true && (
        <p class="view-text run-line" hidden={closed} data-testid="app-runs-run-corrected">
          {t('runs.corrected', { name: run.skill.name })}
        </p>
      )}
      <div class="confirm-buttons" onClickCapture={onePress}>
        {grace !== null && <GraceButtons approval={grace} busy={busy} onDecide={(a, decision) => answer(run.id, (said) => decideListed(a, decision, said))} task={run.task} />}
        {need?.kind === 'confirm' && <HeldButtons run={run} id={need.approval} held={held} busy={busy} answer={answer} />}
        {watch !== null && (
          <a
            class={`ds-button${need !== null && need.kind !== 'confirm' && need.kind !== 'reply' ? ' primary' : ''}`}
            href={href({ view: 'join', session: watch.id, kind: watch.kind })}
            aria-label={t('runs.watch.label', words)}
            data-testid="app-runs-run-watch"
          >
            {t('runs.watch')}
          </a>
        )}
        {theirs !== undefined && (
          <Button busy={busy} testId="app-runs-run-hand-back" label={sessionSays('hand-back', theirs, [run])} onClick={() => answer(run.id, (said) => handBack(theirs, run, said))}>
            {t('lease.hand-back')}
          </Button>
        )}
        <a
          class="ds-button"
          href={stepsHref(run)}
          aria-label={t(going ? 'runs.open.label' : 'runs.open.label.ended', words)}
          data-testid="app-runs-run-open"
        >
          {t('runs.open')}
        </a>
        {!going && run.skill !== null && (
          <Button
            testId="app-runs-run-improve"
            label={t('runs.improve.label', { name: run.skill.name, task: run.task })}
            onClick={() => improveAfter(run)}
          >
            {t('runs.improve')}
          </Button>
        )}
        {folds && (
          <button
            type="button"
            class="ds-button quiet icon run-more"
            aria-expanded={open}
            aria-controls={`app-run-${run.id}-came`}
            aria-label={t('runs.more.label', words)}
            title={t(open ? 'runs.less' : 'runs.more')}
            data-testid="app-runs-run-more"
            onClick={() => setOpen(!open)}
          >
            <Icon icon={chevronDown} />
          </button>
        )}
        {going && (
          // Stop is two presses in place, among many rows a pointer may miss in: the first asks
          // (Stop the run, with Cancel beside it), the second stops. Leaving the two takes it back.
          <span
            class="run-stop"
            onFocusOut={(e) => {
              if (!(e.relatedTarget instanceof Node) || !e.currentTarget.contains(e.relatedTarget)) setStopping(false);
            }}
          >
            <Button
              variant={stopping ? 'danger' : 'quiet'}
              busy={busy}
              testId="app-runs-run-stop"
              label={t('runs.stop.label', words)}
              onClick={() => {
                if (!stopping) setStopping(true);
                else answer(run.id, (said) => stopRun(run, said));
              }}
            >
              {t(stopping ? 'runs.stop.sure' : 'runs.stop')}
            </Button>
            {stopping && (
              <Button variant="quiet" testId="app-runs-run-stop-cancel" onClick={() => setStopping(false)}>
                {t('runs.stop.cancel')}
              </Button>
            )}
          </span>
        )}
      </div>
    </article>
  );
}

/** A double-click answers once: its second press, which lands on the next row's button when the
 * first one's row has gone from under the pointer, does nothing. (A key's press counts 0.) */
function onePress(e: MouseEvent): void {
  if (e.detail > 1 && e.target instanceof Element && e.target.closest('button') !== null) {
    e.stopPropagation();
    e.preventDefault();
  }
}

/** What an ended run came to (why it ended, its summary, the change that failed): a row of the Ended
 * list has them on one line until it is opened, the others as they are. */
function Came({ fold, id, children }: { readonly fold: boolean; readonly id: string; readonly children: ComponentChildren }) {
  return fold ? (
    <div class="run-came" id={id}>
      {children}
    </div>
  ) : (
    <>{children}</>
  );
}

/** What kept a done run's last change from being made, naming it: it failed, or nobody confirmed it
 * in time (an older server's step doesn't say). */
function failedLine(step: NonNullable<Run['failed_step']>): string {
  return t(step.unanswered ? 'runs.unanswered-step' : 'runs.failed-step', { step: step.text });
}

/** The state line of a row kept in place: why its run ended, in words (an admin's are the shorter:
 * who mends a provider is no news to them, and what it answered is, on a line cut at its end), and
 * for one that ended unfinished what its provider or its model said, as plain text. One that is
 * done though its last change failed says which: its pill says only Unfinished, and its model may not say this. */
function keptLine(run: Run, admin: boolean): string {
  if (run.state === 'done' && run.failed_step != null) return failedLine(run.failed_step);
  const why = endedWords(run, admin);
  const summary = keptSummary(run);
  return summary === null ? t(why.key, why.params) : `${t(why.key, why.params)} ${plainOf(summary).trim()}`;
}

/** When the control that has the focus goes from its run's row (its Stop once it ended, its
 * Confirm once answered), or the row moves to another list or goes, the focus follows: to the
 * same control in its new place, else the row's task; with the run gone, or a
 * control that is in no run's row (home's card of another agent's held action), to the heading of the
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
    last.current = { run: card?.dataset['run'] ?? '', control: active.dataset['testid'] ?? null, list: active.closest('section')?.querySelector('h2')?.id ?? null, element: active };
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
