// The skipped lines: a terminal's `--- N lines skipped ---`
// marker stands for lines a congested viewer was spared, and this dialog reads them from the live
// session (`recording_lines`), a page of 1,000 at a time. A tab's `salsa-gap` opens it, as does the
// session menu's Skipped lines… (the newest gap), so the keyboard reaches every gap. A marker that
// matches no gap the session received, a session that has ended, or one whose lines can't be read
// (409 `history_unavailable`) points to its recording instead. A page the recording doesn't reach
// yet (a live recording's tail isn't durable at once) says so and keeps More, as the old page's
// history panel does. More stays in place, busy, while its page loads, and after a
// failed page (it asks again), so the focus it holds stays in the dialog; when it reads the gap's
// last page and goes, the focus moves to the lines. Every line is set as text.

import type { RecordingLines } from '@salsa/api';
import type { TerminalGap } from '@salsa/client';
import { useEffect, useRef, useState } from 'preact/hooks';

import { api, isCode, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Dialog } from '../ds/dialog.tsx';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { type Read, answered, moreShown } from './skipped-read.ts';

/** The most lines one request reads (the server's `count` limit). */
export const PAGE_LINES = 1000;

/** What the dialog shows: a recording's gaps and the one chosen (null: a marker that matches none,
 * whose count is `count`), and whether the session has ended. */
export interface SkippedOpen {
  readonly recording: string;
  readonly gaps: readonly TerminalGap[];
  readonly gap: TerminalGap | null;
  readonly count: number;
  readonly ended: boolean;
}

const gapKey = (g: TerminalGap) => `${g.first}+${g.count}`;

export function Skipped({ id, shown, onClose, returnFocus }: {
  readonly id: string;
  readonly shown: SkippedOpen | null;
  readonly onClose: () => void;
  readonly returnFocus: () => HTMLElement | null;
}) {
  const [gap, setGap] = useState<TerminalGap | null>(null);
  const [read, setRead] = useState<Read>({ state: 'loading', lines: [], pressed: false });
  const asked = useRef(0);
  const list = useRef<HTMLOListElement>(null);
  // More read the gap's last page and goes: the focus it held moves to the lines.
  const focusLines = useRef(false);
  useEffect(() => {
    if (!focusLines.current || read.state !== 'ready') return;
    focusLines.current = false;
    list.current?.focus();
  }, [read]);

  /** Reads the next page of `g`'s lines after `had`; `pressed` when More asked. */
  const page = (recording: string, g: TerminalGap, had: readonly (string | null)[], pressed = false) => {
    const seq = ++asked.current;
    setRead({ state: 'loading', lines: had, pressed });
    const count = Math.min(PAGE_LINES, g.count - had.length);
    api.recordingLines(recording, { first: g.first + had.length, count }).then(
      (answer: RecordingLines) => {
        if (seq !== asked.current) return;
        const next = answered(had, answer, g.count);
        focusLines.current = pressed && !moreShown(next);
        setRead(next);
      },
      (e: unknown) => {
        if (seq !== asked.current) return;
        if (isCode(e, 409, 'history_unavailable')) setRead({ state: 'ended' });
        else setRead({ state: 'error', lines: had, message: e instanceof Error && 'detail' in e ? String(e.detail) : messageOf(e), pressed });
      },
    );
  };

  useEffect(() => {
    asked.current += 1;
    if (shown === null) return;
    setGap(shown.gap);
    if (shown.gap === null || shown.ended) setRead({ state: 'ended' });
    else page(shown.recording, shown.gap, []);
  }, [shown]);

  const choose = (key: string) => {
    if (shown === null) return;
    const g = shown.gaps.find((each) => gapKey(each) === key);
    if (g === undefined) return;
    setGap(g);
    if (shown.ended) setRead({ state: 'ended' });
    else page(shown.recording, g, []);
  };

  const count = gap?.count ?? shown?.count ?? 0;
  const lines = read.state === 'ended' ? [] : read.lines;
  const newestFirst = shown === null ? [] : [...shown.gaps].reverse();
  return (
    <Dialog
      id={`${id}-skipped`}
      open={shown !== null}
      title={t('skipped.title', { count })}
      onClose={onClose}
      returnFocus={returnFocus}
      testId="app-skipped"
      titleTestId="app-skipped-title"
      buttons={
        <Button testId="app-skipped-close" onClick={onClose}>
          {t('skipped.close')}
        </Button>
      }
    >
      {shown !== null && shown.gaps.length > 1 && gap !== null && (
        <Select
          id={`${id}-skipped-gap`}
          testId="app-skipped-gap"
          label={t('skipped.gap')}
          value={gapKey(gap)}
          onChange={choose}
          choices={newestFirst.map((g) => ({
            value: gapKey(g),
            label: t('skipped.gap.choice', { from: g.first + 1, to: g.first + g.count, count: g.count }),
          }))}
        />
      )}
      {read.state === 'ended' && shown !== null ? (
        <p data-testid="app-skipped-ended">
          {t('skipped.ended')}{' '}
          <a href={href({ view: 'recording', id: shown.recording })} data-testid="app-skipped-play">
            {t('skipped.play')}
          </a>
        </p>
      ) : (
        <>
          <p role="status" data-testid="app-skipped-state" class="view-text">
            {read.state === 'loading' ? t('skipped.loading') : t('skipped.shown', { shown: lines.length, count })}
          </p>
          {lines.length > 0 && gap !== null && (
            <ol
              ref={list}
              data-testid="app-skipped-lines"
              class="skipped-lines"
              start={gap.first + 1}
              style={{ '--skipped-digits': String(gap.first + lines.length).length }}
              tabIndex={0}
              aria-label={t('skipped.title', { count })}
            >
              {lines.map((line, k) => (
                <li key={k}>{line ?? t('skipped.unrebuilt')}</li>
              ))}
            </ol>
          )}
          {read.state === 'ready' && read.incomplete && (
            <p data-testid="app-skipped-incomplete" class="view-text">
              {t('skipped.incomplete')}
            </p>
          )}
          {moreShown(read) && gap !== null && shown !== null && (
            <p>
              <Button testId="app-skipped-more" busy={read.state === 'loading'} onClick={() => page(shown.recording, gap, lines, true)}>
                {t('skipped.more')}
              </Button>
            </p>
          )}
          {read.state === 'error' && (
            <p role="alert" data-testid="app-skipped-error" class="ds-error">
              {read.message}
            </p>
          )}
        </>
      )}
    </Dialog>
  );
}
