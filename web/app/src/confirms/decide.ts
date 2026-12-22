// A pending confirmation decided where it is listed (the Inbox's cards, the runs view's rows,
// home's Needs you): the decision sent, then the words that say how it went, and the app's lists
// without it, read again. A module that the Inbox's chunk and the runs view's share.

import type { Approval } from '@salsa/api';

import { api, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { t } from '../messages/index.ts';
import { decidedText } from './model.ts';
import { decided } from './waiting.ts';

/** Confirms or declines `a`, then calls `said` with what to say (its decision, or why it couldn't
 * be: decided or gone meanwhile, or the error), or with null once the sign-in ended. */
export function decideListed(a: Approval, decision: 'confirm' | 'decline', said: (text: string | null) => void): void {
  api.approvalDecide(a.id, { decision }).then(
    (done) => {
      said(decidedText(done));
      decided(a.id);
    },
    (e: unknown) => {
      said(signedOut(e) ? null : isCode(e, 412) || notFound(e) ? t('confirm.stale') : messageOf(e));
      decided(a.id);
    },
  );
}
