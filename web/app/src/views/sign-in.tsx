// Sign-in: a
// welcome card with Salsa's mark and name, a line about what Salsa is, and the ways this server signs
// people in, read from `GET /auth/methods` first (on a failure, as an identity provider's and no
// first run), the primary one first: the identity provider's, else a passkey's (where the browser has
// passkeys); and a note and a link while first run is open. A link to the identity provider comes
// back to `return_to`.
//
// A sign-in that failed says why in the card, with Try again where trying again can help: a passkey's
// tries the passkey again, and the identity provider's (`login_error`, on the way back from it) goes
// to it again. The focus stays on a control as the alert goes: Try again's passkey sign-in moves it to
// Sign in with a passkey, which then is busy.

import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { keyRound } from '../ds/icons.ts';
import { codeText, t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { SignInError, type SignInMethods, signInHref, signInMethods, signInWithPasskey } from '../sign-in.ts';
import { passkeysSupported } from '../webauthn.ts';
import { Loading, Welcome } from './states.tsx';
import { User } from './user.ts';

/** What the view goes on with when `/auth/methods` fails: today's sign-in. */
const FALLBACK: SignInMethods = { oidc: true, first_run: false };

/** The failures that another try with the identity provider can't mend: there is none, the
 * account is turned off, or a Guacamole JSON join found no session open (its application signs
 * the person in again). */
const FINAL = new Set(['login_unavailable', 'login_disabled', 'join_not_open']);

/** What failed, and what Try again does: the passkey again, the identity provider again, or nothing. */
interface Problem {
  readonly text: string;
  readonly again: 'passkey' | 'oidc' | null;
}

/** Why a passkey's sign-in failed, in words. */
function passkeyProblem(e: unknown): Problem {
  // The browser's own refusal: cancelled, timed out, or no passkey of this server on the device.
  if (e instanceof DOMException) return { text: t('sign-in.passkey.cancelled'), again: 'passkey' };
  if (e instanceof SignInError) {
    if (e.status === 403) return { text: t('sign-in.passkey.disabled'), again: null };
    return { text: t('sign-in.passkey.failed'), again: 'passkey' };
  }
  // No answer: the server or the network is down.
  return { text: t('sign-in.unreachable'), again: 'passkey' };
}

export function SignInView({ loginError, returnTo }: { readonly loginError: string | null; readonly returnTo: string | null }) {
  const { reload } = useContext(User);
  const [methods, setMethods] = useState<SignInMethods | null>(null);
  const [busy, setBusy] = useState(false);
  const passkeyButton = useRef<HTMLButtonElement>(null);
  const [problem, setProblem] = useState<Problem | null>(() =>
    loginError === null ? null : { text: codeText('sign-in.error', loginError), again: FINAL.has(loginError) ? null : 'oidc' },
  );

  useEffect(() => {
    let live = true;
    signInMethods().then(
      (answer) => live && setMethods(answer),
      () => live && setMethods(FALLBACK),
    );
    return () => {
      live = false;
    };
  }, []);

  const withPasskey = () => {
    setBusy(true);
    setProblem(null);
    signInWithPasskey().then(
      () => {
        setBusy(false);
        // The shell loads `me`, and goes on to `return_to` or home.
        reload();
      },
      (e: unknown) => {
        setBusy(false);
        setProblem(passkeyProblem(e));
      },
    );
  };

  const again = () => {
    // Try again goes with the alert: the focus goes to the passkey's button, busy now.
    passkeyButton.current?.focus();
    withPasskey();
  };

  const passkey = methods !== null && passkeysSupported();
  const oidc = methods?.oidc === true;
  return (
    <Welcome testId="app-sign-in" title={t('sign-in.title')}>
      {problem !== null && (
        <div class="welcome-problem" data-testid="app-sign-in-problem">
          <p role="alert" data-testid="app-sign-in-error">
            {problem.text}
          </p>
          {problem.again === 'passkey' && passkey && (
            <Button size="small" testId="app-sign-in-again" onClick={again}>
              {t('sign-in.again')}
            </Button>
          )}
          {problem.again === 'oidc' && oidc && (
            <a class="ds-button secondary small" href={signInHref(returnTo)} data-testid="app-sign-in-again">
              {t('sign-in.again')}
            </a>
          )}
        </div>
      )}
      {methods === null ? (
        <Loading />
      ) : (
        <>
          <div class="sign-in-methods">
            {oidc && (
              <a class="ds-button primary" href={signInHref(returnTo)} data-testid="app-sign-in-oidc">
                {t('sign-in.button')}
              </a>
            )}
            {passkey && (
              <Button variant={oidc ? 'secondary' : 'primary'} icon={keyRound} busy={busy} testId="app-sign-in-passkey" buttonRef={passkeyButton} onClick={withPasskey}>
                {t('sign-in.passkey')}
              </Button>
            )}
          </div>
          {methods.first_run && (
            <p data-testid="app-sign-in-first-run" class="view-text welcome-note">
              {t('sign-in.first-run')}{' '}
              <a href={href({ view: 'first-run' })} data-testid="app-sign-in-setup">
                {t('sign-in.setup')}
              </a>
            </p>
          )}
        </>
      )}
    </Welcome>
  );
}
