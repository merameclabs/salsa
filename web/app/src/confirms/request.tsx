// An agent's request for a person at the keyboard (a sign-in, a code, a CAPTCHA, something to
// approve, help), as the Inbox lists it among the confirmations: a card of the same shape, since it
// waits for the person as they do and the banner's Inbox counts it with them. Who wants what of the
// person, on which target, in plain words (`Your agent wants you to sign in on dev-vnc`); in small
// print whose agent it is and the session's kind, since when it has asked and how long is left; the
// run's task; and the agent's own words, as text, under the label that says whose they are. Its
// action is the way to the session, where the person takes over: Watch (a desktop's, or each of a
// terminal's jobs). A session with nothing to watch (a terminal's with no job) has Hand back, which
// ends the request once the person did what it asked elsewhere, and for a run its steps.

import type { AgentSession, Run } from '@salsa/api';

import { Button } from '../ds/button.tsx';
import { t } from '../messages/index.ts';
import { href, stepsHref } from '../routes.ts';
import { spanText } from '../runs/glance.ts';
import { when } from '../when.ts';
import { runWords } from '../workspace/agent-model.ts';
import { heldWhen, kindText, requestWants, watches } from './model.ts';
import { sessionSays } from './waiting.ts';

export interface RequestCardProps {
  readonly session: AgentSession;
  /** The run whose agent asks, when it is a run's. */
  readonly run: Run | null;
  /** Its hand-back is on its way. */
  readonly busy: boolean;
  readonly now: number;
  readonly onHandBack: (session: AgentSession) => void;
}

export function RequestCard({ session: s, run, busy, now, onHandBack }: RequestCardProps) {
  const request = s.request;
  if (request === null) return null;
  const headingId = `app-request-${s.handle}-what`;
  const links = watches(s);
  const runs = run === null ? [] : [run];
  // Since when the run has waited (from before a restart of the server), else the request's time.
  const since = run?.since ?? request.created;
  return (
    <article class="confirm-card" data-testid="app-request" data-handle={s.handle} aria-labelledby={headingId}>
      <h3 id={headingId} class="confirm-what" data-testid="app-request-plain">
        {requestWants(s, run)}
      </h3>
      <div class="confirm-meta">
        <p class="confirm-who" data-testid="app-request-what">
          {run === null ? kindText(s) : `${t('confirm.kind.run')} · ${kindText(s)}`}
        </p>
        <p class="confirm-expires">
          <time dateTime={since} data-testid="app-request-asked">
            {t('inbox.request.since', { when: heldWhen(since) })}
          </time>
          {request.expires_at !== null && (
            <>
              {' · '}
              <time dateTime={request.expires_at} title={when(request.expires_at)} data-testid="app-request-expires">
                {t('confirm.expires.in', { time: spanText(Date.parse(request.expires_at) - now) })}
              </time>
            </>
          )}
        </p>
      </div>
      {run !== null && (
        <p class="confirm-run" data-testid="app-request-run">
          <span class="confirm-label">{t('confirm.for-run')}</span> <span data-testid="app-request-run-task">{run.task}</span>
        </p>
      )}
      {request.reason !== '' && (
        <div class="confirm-why">
          {/* The agent's words, as text, under the label that says whose they are. */}
          <p class="confirm-label" data-testid="app-request-label">
            {t('lease.request.words')}
          </p>
          <p class="confirm-words" data-testid="app-request-reason">
            {request.reason}
          </p>
        </div>
      )}
      <div class="confirm-buttons">
        {links.map((w, k) => (
          <a
            key={w.id}
            class={`ds-button${k === 0 ? ' primary' : ''}`}
            href={href({ view: 'join', session: w.id, kind: w.kind })}
            aria-label={w.kind === 'desktop' ? sessionSays('watch', s, runs) : undefined}
            data-testid="app-request-watch"
          >
            {w.label}
          </a>
        ))}
        {links.length === 0 && (
          <Button busy={busy} testId="app-request-hand-back" label={sessionSays('hand-back', s, runs)} onClick={() => onHandBack(s)}>
            {t('lease.hand-back')}
          </Button>
        )}
        {links.length === 0 && run !== null && (
          <a class="ds-button quiet" href={stepsHref(run)} aria-label={t('runs.open.label', runWords(run))} data-testid="app-request-steps">
            {t('runs.open')}
          </a>
        )}
      </div>
    </article>
  );
}
