// What a run's model said, on a run's card: the Runs view's and
// home's Needs you. A run whose agent answered in words and waits shows the answer's first lines,
// with **Mark done** beside Reply, which ends it done, the answer its summary (`run_done`); an
// ended run shows its summary's, after why it ended (a failed run's reason: whose it is to mend).

import type { Run } from '@salsa/api';

import { api, messageOf, signedOut } from '../api.ts';
import { refresh } from '../confirms/waiting.ts';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { endedWords } from './model.ts';
import { plainOf } from './plain.ts';
import { runWords } from '../workspace/agent-model.ts';

/** What a run's model said, as a card shows it: its answer or
 * its summary, the first lines of its words as plain text, the whole in the tooltip. */
export function RunWords({ label, text, testId }: { readonly label?: string; readonly text: string; readonly testId: string }) {
  const words = plainOf(text);
  return (
    <p class={`run-words${label === undefined ? '' : ' run-answer'}`} title={words} data-testid={testId}>
      {label !== undefined && <span class="run-words-label">{label} </span>}
      {words}
    </p>
  );
}

/** Why `run` ended, in words: whose a failed run's reason is
 * to mend, and for an admin whose provider refused it, the link to mend it by. */
export function EndedWhy({ run, admin, testId }: { readonly run: Run; readonly admin: boolean; readonly testId: string }) {
  const words = endedWords(run, admin);
  return (
    <>
      {t(words.key, words.params)}
      {words.key === 'runs.why.provider.admin' && (
        <>
          {' '}
          <a href={href({ view: 'admin-providers' })} data-testid={`${testId}-mend`}>
            {t('runs.why.provider.open')}
          </a>
        </>
      )}
    </>
  );
}

/** Ends `run`, which waits with its answer, done (`run_done`); `said` hears what to say of it, or
 * null when the person is signed out. */
export function markDone(run: Run, said: (words: string | null) => void): void {
  api.runDone(run.id).then(
    () => {
      said(t('runs.done.said', runWords(run)));
      refresh();
    },
    (e: unknown) => {
      said(signedOut(e) ? null : messageOf(e));
      refresh();
    },
  );
}
