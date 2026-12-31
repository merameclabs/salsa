// A grace hold as a person sees it: an agent's call that a
// `@hold("grace")` permit holds a few seconds for a person to stop, and then runs with no one's
// decision. Its countdown ("The agent will type on desk in 4 s"), with Stop (declines it: the agent
// is told, and nothing runs) and Run now (lets it run at once): on its card in the Inbox, and in the
// watching tab of its session, above the desktop where its targets are marked.
//
// The countdown reads the approval's `grace_until` against this device's clock, a quarter of a
// second at a time, and stops at 0: the server lets the call go then, and what waits for the person
// no longer lists it.

import type { Approval } from '@salsa/api';
import { useEffect, useRef, useState } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { useFocusKept } from '../ds/focus-kept.ts';
import { t } from '../messages/index.ts';
import { decideListed, useAnswers } from './decide.ts';
import { graceLabel, graceLeft, graceText } from './model.ts';

/** A double-click on a card's or a row's buttons decides once: its second press, which lands on
 * the next one's button when the first one's card has gone from under the pointer, does nothing.
 * (A key's press counts 0.) */
export function onePress(e: MouseEvent): void {
  if (e.detail > 1 && e.target instanceof Element && e.target.closest('button') !== null) {
    e.stopPropagation();
    e.preventDefault();
  }
}

/** How often a countdown reads the clock. */
const TICK_MS = 250;

/** The countdown, as a timer a screen reader reads when asked, not at each second: the clock read
 * until it is at 0; nothing for a confirmation. `short` under a heading that says who does what
 * (a card's): "It runs in 4 s unless you stop it". */
export function GraceCountdown({ approval: a, short = false }: { readonly approval: Approval; readonly short?: boolean }) {
  const [now, setNow] = useState(Date.now);
  const left = graceLeft(a, now);
  useEffect(() => {
    if (!left) return undefined;
    const timer = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(timer);
  }, [a.id, !left]);
  return left === null ? null : (
    <p class="confirm-grace" role="timer" data-testid="app-confirm-grace">
      {short ? (left > 0 ? t('confirm.grace.short', { left }) : t('confirm.grace.short.now')) : graceText(a, left)}
    </p>
  );
}

export interface GraceButtonsProps {
  readonly approval: Approval;
  readonly busy?: boolean;
  /** Stop declines it, Run now confirms it. */
  readonly onDecide: (approval: Approval, decision: 'confirm' | 'decline') => void;
  /** Whose it is, for the buttons' names (`graceLabel`). */
  readonly task?: string | null;
}

/** Stop and Run now. */
export function GraceButtons({ approval: a, busy = false, onDecide, task = null }: GraceButtonsProps) {
  return (
    <>
      <Button variant="primary" busy={busy} testId="app-confirm-no" label={graceLabel(a, 'stop', task)} onClick={() => onDecide(a, 'decline')}>
        {t('confirm.stop')}
      </Button>
      <Button busy={busy} testId="app-confirm-yes" label={graceLabel(a, 'go', task)} onClick={() => onDecide(a, 'confirm')}>
        {t('confirm.go')}
      </Button>
    </>
  );
}

export interface GraceBarProps {
  /** The grace holds that wait on the session (`gracesOf`). */
  readonly graces: readonly Approval[];
  /** Says how a Stop or a Run now went ('' as it is sent). */
  readonly onSaid: (text: string) => void;
  /** Where the focus goes when the last hold goes with it (stopped, let go, run out). */
  readonly fallback: () => HTMLElement | null;
}

/** The watching tab's bar over its desktop: each grace hold that waits on the session, counting
 * down, with Stop and Run now. Nothing while none waits. A hold that goes with the focus (Stop, Run
 * now, its grace run out) gives it to the next one's Stop, else to `fallback`, never to the page's
 * body: the bar's box stays, empty, so that the focus can be followed out of it. */
export function GraceBar({ graces, onSaid, fallback }: GraceBarProps) {
  const [busy, answer] = useAnswers(onSaid);
  const box = useRef<HTMLDivElement>(null);
  useFocusKept({ root: () => box.current, item: '.grace-item', control: '[data-testid="app-confirm-no"]', fallback }, [graces]);
  const onDecide = (a: Approval, decision: 'confirm' | 'decline') => answer(a.id, (said) => decideListed(a, decision, said));
  return (
    <div class="grace-bars" ref={box}>
      {graces.length > 0 && (
        <div class="grace-bar" data-testid="app-session-grace">
          {graces.map((a) => (
            <div key={a.id} class="grace-item" data-id={a.id}>
              <GraceCountdown approval={a} />
              <div class="confirm-buttons">
                <GraceButtons approval={a} busy={busy === a.id} onDecide={onDecide} />
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
