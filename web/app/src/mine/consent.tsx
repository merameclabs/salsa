// The consent page:
// `/app/consent/ID`, where `GET /oauth/authorize` sends the browser with a hosted
// MCP client's authorization request. Signed out, the shell goes to sign-in, whose `return_to`
// brings the person back here.
//
// It reads the request (`authorization_request_get`): a `redirect` (a remembered consent's code,
// or an error for the app) leaves at once; `refused` says why the app can't be used; `consent`
// shows the app, its client ID, where its identity comes from, where it returns (with a warning
// for a loopback redirect), and the person's targets, each a box, all checked, or only a narrowed
// grant's (`app_list` gives each app's `targets`). Allow and Deny send the decision
// (`authorization_request_decide`) with `fetch`, and the browser goes to the answer's location
// with `location.assign`: a form post would be stopped by the CSP's `form-action 'self'` at its
// redirect to the app. With every box checked, Allow allows every target the person may use;
// else it narrows the grant to the checked ones; with none checked it says so and sends nothing.
//
// Everything the app sent (its name, its client ID) is text, never markup.

import type { AuthorizationRequest, ConnectedApp } from '@salsa/api';
import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { allPages, api, fieldErrors, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { CheckboxGroup } from '../ds/checkbox-group.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { type ConsentAnswer, allowBody, initialTargets, kindText } from './model.ts';

type Shown =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'gone' }
  | { readonly state: 'refused'; readonly detail: string }
  | { readonly state: 'ready'; readonly answer: ConsentAnswer }
  | { readonly state: 'leaving' };

/** Leaves the app for `url`: the app's redirect URI. */
function leave(url: string): void {
  window.location.assign(url);
}

export function ConsentView({ id }: { readonly id: string }) {
  const { signedOut: onSignedOut } = useContext(User);
  const [shown, setShown] = useState<Shown>({ state: 'loading' });
  const [checked, setChecked] = useState<readonly string[]>([]);
  const [targetsError, setTargetsError] = useState<string | undefined>(undefined);
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const asked = useRef(0);

  const failed = (e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else if (notFound(e)) setShown({ state: 'gone' });
    else setShown({ state: 'error', message: messageOf(e) });
  };

  const load = () => {
    const seq = ++asked.current;
    setShown({ state: 'loading' });
    api.authorizationRequestGet(id).then(
      (answer: AuthorizationRequest) => {
        if (seq !== asked.current) return;
        if (answer.state === 'redirect') {
          setShown({ state: 'leaving' });
          leave(answer.location);
          return;
        }
        if (answer.state === 'refused') {
          setShown({ state: 'refused', detail: answer.detail });
          return;
        }
        // A narrowed grant's targets start checked; without one (or the list), every target.
        allPages((cursor) => api.appList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor }))
          .catch((): ConnectedApp[] => [])
          .then((apps) => {
            if (seq !== asked.current) return;
            setChecked(initialTargets(answer, apps));
            setShown({ state: 'ready', answer });
          });
      },
      (e: unknown) => {
        if (seq === asked.current) failed(e);
      },
    );
  };
  useEffect(load, [id]);

  const decide = (answer: ConsentAnswer, decision: 'allow' | 'deny') => {
    setFailure(null);
    setTargetsError(undefined);
    if (decision === 'allow' && answer.targets.length > 0 && checked.length === 0) {
      setTargetsError(t('consent.targets-required'));
      document.getElementById('app-consent-targets')?.focus();
      return;
    }
    setBusy(true);
    const body = decision === 'allow' ? allowBody(answer.targets, checked) : { decision };
    api.authorizationRequestDecide(id, body).then(
      ({ location }) => {
        setShown({ state: 'leaving' });
        leave(location);
      },
      (e: unknown) => {
        setBusy(false);
        const target = fieldErrors(e).find((f) => f.name === '/targets');
        if (target !== undefined) setTargetsError(target.detail);
        else if (signedOut(e) || notFound(e)) failed(e);
        else setFailure(messageOf(e));
      },
    );
  };

  switch (shown.state) {
    case 'loading':
      return <Loading />;
    case 'error':
      return <ErrorState message={shown.message} onRetry={load} />;
    case 'gone':
      return (
        <p role="alert" class="state-error" data-testid="app-consent-gone">
          {t('consent.gone')}
        </p>
      );
    case 'refused':
      return (
        <p role="alert" class="state-error" data-testid="app-consent-refused">
          {t('consent.refused', { detail: shown.detail })}
        </p>
      );
    case 'leaving':
      return (
        <p role="status" class="view-text" data-testid="app-consent-leaving">
          {t('consent.leaving')}
        </p>
      );
    case 'ready':
      break;
  }
  const { answer } = shown;
  const { client } = answer;
  return (
    <div class="consent" data-testid="app-consent-request">
      <p data-testid="app-consent-wants">{t('consent.wants', { app: client.name, user: answer.user.email ?? t('consent.you') })}</p>
      <dl class="user-details" data-testid="app-consent-details" aria-label={t('consent.details')}>
        <dt>{t('consent.client-id')}</dt>
        <dd>
          <code data-testid="app-consent-client-id">{client.client_id}</code>
        </dd>
        <dt>{t('consent.identity')}</dt>
        <dd data-testid="app-consent-kind">{kindText(answer)}</dd>
        <dt>{t('consent.returns')}</dt>
        <dd data-testid="app-consent-redirect">{client.redirect_host}</dd>
      </dl>
      {client.loopback && (
        <p class="consent-warning" data-testid="app-consent-loopback">
          {t('consent.loopback')}
        </p>
      )}
      {answer.targets.length === 0 ? (
        <p data-testid="app-consent-no-targets">{t('consent.targets.none')}</p>
      ) : (
        <CheckboxGroup
          id="app-consent-targets"
          choiceTestId="app-consent-target"
          legend={t('consent.targets')}
          description={t('consent.targets.help')}
          choices={answer.targets.map((name) => ({ value: name, label: name }))}
          values={checked}
          onChange={(values) => {
            setChecked(values);
            if (values.length > 0) setTargetsError(undefined);
          }}
          error={targetsError}
          disabled={busy}
        />
      )}
      {failure !== null && (
        <p role="alert" class="state-error" data-testid="app-consent-error">
          {failure}
        </p>
      )}
      <div class="consent-actions">
        <Button variant="primary" busy={busy} testId="app-consent-allow" onClick={() => decide(answer, 'allow')}>
          {t('consent.allow')}
        </Button>
        <Button busy={busy} testId="app-consent-deny" onClick={() => decide(answer, 'deny')}>
          {t('consent.deny')}
        </Button>
      </div>
    </div>
  );
}
