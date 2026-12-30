// A confirmation as a person reads it: what, in plain words (`Run a command on prod-ssh`) and as the policy
// names it (the agent, its kind, the action and the target), the run and task it is for, the detail (the command after
// its setup, the path or the signal), a desktop act's window (its title, where the server reads it), why (the agent's words, under a label that says whose they
// are), the model's safety checks, the screen a desktop act was held on with a numbered marker on
// each place it acts (and the box of the field a type_secret types into) and what the confirmation binds, since when it is held and when it expires;
// with Confirm and Decline while it is pending, and the link to its session to see it first. A
// grace hold's card counts down to when it runs, with no expiry, and Stop and Go now
// instead (grace.tsx). Those
// three are named by whose it is too (its run's task, else its agent: `decideLabel`), so that two
// runs held on one target don't read alike in a list of the page's buttons and links.
//
// It holds no state and calls nothing: the inbox, the confirmation's own page, and an embedder
// (the embed kit's confirmations inbox) give it the confirmation and take the decision.
// Every text is the agent's, or an app's metadata, and is rendered as text, never as markup.

import type { Approval } from '@salsa/api';

import { shown } from '@salsa/client';
import { Button } from '../ds/button.tsx';
import { t } from '../messages/index.ts';
import { when } from '../when.ts';
import { GraceButtons, GraceCountdown } from './grace.tsx';
import { approverText, bindsKey, decidable, decideLabel, detailText, plainText, safetyLines, screenFigure, seeLabel, whatText } from './model.ts';

export interface ConfirmationCardProps {
  readonly approval: Approval;
  /** A decision is on its way. */
  readonly busy?: boolean;
  readonly onDecide: (approval: Approval, decision: 'confirm' | 'decline') => void;
  /** The heading's level: 3 in the inbox's list, 2 on the confirmation's own page. */
  readonly level?: 2 | 3;
  /** The task of the agent run it holds, when it is a run's. */
  readonly task?: string | null;
  /** The task its controls are named by, when the page says it outside the card (home, above it):
   * else `task`. */
  readonly named?: string | null;
  /** Where its session is seen (a watch of it, or its run's agent panel), when it is known. */
  readonly see?: string | null;
  /** Since when its run has waited for it, when it is a run's: from before a restart of the server
   * that held the same action again under this approval. Else
   * the approval's own time. */
  readonly since?: string | null;
}

export function ConfirmationCard({ approval: a, busy = false, onDecide, level = 3, task = null, named = task, see = null, since = null }: ConfirmationCardProps) {
  const detail = detailText(a);
  const safety = safetyLines(a);
  const figure = screenFigure(a);
  const binds = bindsKey(a);
  const Heading = level === 2 ? 'h2' : 'h3';
  const headingId = `app-confirm-${a.id}-what`;
  const held = since ?? a.created_at;
  const approver = approverText(a);
  const grace = a.grace_until !== null;
  return (
    <article class="confirm-card" data-testid="app-confirm" data-id={a.id} aria-labelledby={headingId}>
      <Heading id={headingId} class="confirm-what" data-testid="app-confirm-plain">
        {plainText(a)}
      </Heading>
      {grace && decidable(a) && <GraceCountdown approval={a} />}
      <p class="confirm-who" data-testid="app-confirm-what">
        {whatText(a)}
      </p>
      {approver !== null && (
        <p class="confirm-run" data-testid="app-confirm-approver">
          {approver}
        </p>
      )}
      {task !== null && (
        <p class="confirm-run" data-testid="app-confirm-run">
          <span class="confirm-label">{t('confirm.for-run')}</span> <span data-testid="app-confirm-run-task">{task}</span>
        </p>
      )}
      {detail !== null && (
        <pre class="confirm-detail" data-testid="app-confirm-detail">
          <code>{shown(detail)}</code>
        </pre>
      )}
      {a.window !== null && (
        <p class="confirm-window" data-testid="app-confirm-window">
          <span class="confirm-label">{t('confirm.window')}</span> <span data-testid="app-confirm-window-title">{shown(a.window)}</span>
        </p>
      )}
      {a.justification !== null && a.justification !== '' && (
        <div class="confirm-why" data-testid="app-confirm-why">
          <p class="confirm-label">{t('confirm.why')}</p>
          <p class="confirm-words" data-testid="app-confirm-why-text">
            {shown(a.justification)}
          </p>
        </div>
      )}
      {safety.length > 0 && (
        <div class="confirm-safety" data-testid="app-confirm-safety">
          <p class="confirm-label">{t('confirm.safety')}</p>
          <ul>
            {safety.map((line, k) => (
              <li key={k}>{shown(line)}</li>
            ))}
          </ul>
        </div>
      )}
      {figure !== null && (
        <figure class="confirm-screen" data-testid="app-confirm-screen">
          {/* A large desktop's words are too small here: it opens at its full size. */}
          <a href={figure.src} target="_blank" rel="noopener" data-testid="app-confirm-screen-open">
            <img
              src={figure.src}
              alt={t(figure.field === null ? 'confirm.screen.alt' : 'confirm.screen.alt-field')}
              data-testid="app-confirm-screen-image"
            />
          </a>
          {figure.field !== null && (
            <span
              class="confirm-field"
              data-testid="app-confirm-field"
              aria-hidden="true"
              style={{ left: figure.field.left, top: figure.field.top, width: figure.field.width, height: figure.field.height }}
            />
          )}
          {figure.markers.map((m) => (
            <span key={m.n} class="confirm-target" data-testid="app-confirm-target" aria-hidden="true" style={{ left: m.left, top: m.top }}>
              {m.n}
            </span>
          ))}
        </figure>
      )}
      {binds !== null && (
        <p class="confirm-binds" data-testid="app-confirm-binds">
          {t(binds)}
        </p>
      )}
      <p class="confirm-expires">
        <time dateTime={held} data-testid="app-confirm-held">
          {t('confirm.held', { when: when(held) })}
        </time>
        {/* A grace hold runs when its countdown ends, long before it would expire. */}
        {!grace && (
          <>
            {' · '}
            <time dateTime={a.expires_at} data-testid="app-confirm-expires">
              {t('confirm.expires', { when: when(a.expires_at) })}
            </time>
          </>
        )}
      </p>
      {decidable(a) && (
        <div class="confirm-buttons">
          {grace ? (
            <GraceButtons approval={a} busy={busy} onDecide={onDecide} task={named} />
          ) : (
            <>
              <Button variant="primary" busy={busy} testId="app-confirm-yes" label={decideLabel(a, 'confirm', named)} onClick={() => onDecide(a, 'confirm')}>
                {t('confirm.yes')}
              </Button>
              <Button busy={busy} testId="app-confirm-no" label={decideLabel(a, 'decline', named)} onClick={() => onDecide(a, 'decline')}>
                {t('confirm.no')}
              </Button>
            </>
          )}
          {see !== null && (
            <a class="ds-button quiet" href={see} aria-label={seeLabel(a, named)} data-testid="app-confirm-see">
              {t('confirm.see')}
            </a>
          )}
        </div>
      )}
    </article>
  );
}
