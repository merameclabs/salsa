// A pending confirmation decided where it is listed (the Inbox's cards, the runs view's rows,
// home's Waiting for you): the decision sent, then the words that say how it went, and the app's lists
// without it, read again; and what the views that list what waits share: what waits, as they are
// drawn (`useWaiting`), and one answer at a time (`useAnswers`). A module that the Inbox's chunk and the runs view's share.

import type { Approval } from '@salsa/api';
import { useLayoutEffect, useState } from 'preact/hooks';

import { api, isCode, messageOf, notFound } from '../api.ts';
import { t } from '../messages/index.ts';
import { decidedText } from './model.ts';
import { type Waiting, decided, onWaiting, refreshIfIdle, waiting } from './waiting.ts';

/** Confirms or declines `a`, then calls `said` with what to say: its decision (and whose it was,
 * by its run's `task`, where the list knows it), or why it couldn't be (decided or gone meanwhile,
 * or the error). */
export function decideListed(a: Approval, decision: 'confirm' | 'decline', said: (text: string) => void, task: string | null = null): void {
  api.approvalDecide(a.id, { decision }).then(
    (done) => {
      said(decidedText(done, task));
      decided(a.id);
    },
    (e: unknown) => {
      said(isCode(e, 412) || notFound(e) ? t('confirm.stale') : messageOf(e));
      decided(a.id);
    },
  );
}

/** What waits for the person, from the app's one poller, as it changes: asked as the view is
 * placed, not after its first frame. */
export function useWaiting(): Waiting {
  const [read, setRead] = useState<Waiting>(waiting);
  useLayoutEffect(() => {
    setRead(waiting());
    const off = onWaiting(setRead);
    refreshIfIdle();
    return off;
  }, []);
  return read;
}

/** Sends one answer for item `id`; `send` hears what to say of it. */
export type Answer = (id: string, send: (said: (words: string) => void) => void) => void;

/** The item whose answer is on its way (its id, or null), and what sends one: `send` for item `id`,
 * which hears what to say of it; `said` is told that, and '' as it is sent. */
export function useAnswers(said: (words: string) => void): readonly [string | null, Answer] {
  const [busy, setBusy] = useState<string | null>(null);
  const answer: Answer = (id, send) => {
    setBusy(id);
    said('');
    send((words) => {
      setBusy(null);
      said(words);
    });
  };
  return [busy, answer];
}
