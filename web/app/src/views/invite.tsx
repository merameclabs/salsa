// An invitation's link: `/app/invite#code=…`, which an admin made in Users and
// gave the person. The view reads the code from the URL's fragment and takes it out of the URL, as
// first run's does, then asks the server who it invites (`sign-in.ts`'s `startInvitation`). The
// person adds a passkey on this device (`acceptInvitation`), which makes their account and signs
// them in: the shell loads `me`, and the app goes home. Add a passkey asks the server again first,
// so that a link withdrawn, used or blocked since the page read it is refused before the browser
// makes a passkey. A link that was used, withdrawn, has expired or can't be used says so, with the
// way to sign in (or home, for someone signed in). The link opened again in the same tab is read
// again.
//
// Someone signed in already (an admin trying the link, a colleague's browser) is told so, and signs
// out here before they can join: joining would end their session and sign the browser in as the
// invited person.
//
// The page says who invited the person, to which server (its address), and as whom,
// with one action, Add a passkey and sign in; then home.
//
// The body of its page: the shell gives it its root and heading (the welcome card), and loads it with
// the person's views' chunk.

import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { keyRound } from '../ds/icons.ts';
import { codeFromFragment } from '../first-run.ts';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { BASE, href } from '../routes.ts';
import { SignInError, type StartedInvitation, acceptInvitation, signOut, startInvitation } from '../sign-in.ts';
import { passkeysSupported } from '../webauthn.ts';
import { when } from '../when.ts';
import { Loading } from './states.tsx';
import { User } from './user.ts';

type Read =
  | { readonly state: 'loading' }
  | { readonly state: 'refused'; readonly message: string }
  | { readonly state: 'failed'; readonly message: string }
  | { readonly state: 'ready'; readonly invitation: StartedInvitation };

/** Where the history entry keeps the code once it is out of the URL, so that a reload of the tab
 * still has it (and the URL, its title and the address bar don't). */
const KEPT = 'salsaInviteCode';

/** The fragment's code, else the one this history entry kept; taken out of the URL, and kept in the
 * entry's state. */
function takeCode(): string | null {
  const kept: unknown = (history.state as Record<string, unknown> | null)?.[KEPT];
  const code = codeFromFragment(location.hash) ?? (typeof kept === 'string' ? kept : null);
  if (location.hash !== '' || code !== null) {
    const state = code === null ? history.state : { ...((history.state as object | null) ?? {}), [KEPT]: code };
    history.replaceState(state, '', location.pathname + location.search);
  }
  return code;
}

export function InviteView() {
  const { user, reload, signedOut } = useContext(User);
  const who = user.state === 'ready' && user.me.kind !== 'dev' ? (user.me.email ?? user.me.name ?? user.me.id) : null;
  const [signingOut, setSigningOut] = useState(false);
  const [code, setCode] = useState(takeCode);
  const [read, setRead] = useState<Read>({ state: 'loading' });
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // The link opened again in this tab changes the fragment alone: no new page, so the view takes it.
  useEffect(() => {
    const taken = () => {
      if (codeFromFragment(location.hash) === null) return;
      const again = takeCode();
      if (again === null) return;
      setCode(again);
      setError(null);
      setAttempt((n) => n + 1);
    };
    window.addEventListener('hashchange', taken);
    return () => window.removeEventListener('hashchange', taken);
  }, []);

  useEffect(() => {
    if (code === null) {
      setRead({ state: 'refused', message: t('invite.no-code') });
      return;
    }
    let live = true;
    setRead({ state: 'loading' });
    startInvitation(code).then(
      (invitation) => live && setRead({ state: 'ready', invitation }),
      (e: unknown) => {
        if (!live) return;
        if (e instanceof SignInError && e.status === 404) setRead({ state: 'refused', message: e.message });
        else setRead({ state: 'failed', message: e instanceof SignInError ? e.message : t('invite.unreachable') });
      },
    );
    return () => {
      live = false;
    };
  }, [attempt]);

  // Joined, they go home once the server has said who they are: sooner, home finds nobody signed in
  // and shows sign-in for a moment.
  const joined = useRef(false);
  useEffect(() => {
    if (joined.current && user.state !== 'loading') go(BASE, { replace: true });
  }, [user]);

  const accept = () => {
    if (code === null || read.state !== 'ready') return;
    setBusy(true);
    setError(null);
    acceptInvitation(code).then(
      () => {
        joined.current = true;
        reload();
      },
      (e: unknown) => {
        setBusy(false);
        if (e instanceof SignInError && e.status === 404) {
          // Used, withdrawn, expired or blocked since the page read it.
          setRead({ state: 'refused', message: e.message });
          return;
        }
        // The next try starts a ceremony of its own.
        if (e instanceof DOMException || (e instanceof SignInError && e.status === 401)) {
          // The browser's own refusal of the passkey (cancelled, or no authenticator), or the
          // finish's 401: the passkey wasn't registered.
          setError(t('invite.passkey-failed'));
        } else if (e instanceof SignInError) {
          setError(e.message);
        } else {
          // No answer: the server or the network is down.
          setError(t('invite.unreachable'));
        }
      },
    );
  };

  const leave = () => {
    setSigningOut(true);
    setError(null);
    signOut().then(
      () => {
        setSigningOut(false);
        signedOut();
      },
      () => {
        setSigningOut(false);
        setError(t('invite.unreachable'));
      },
    );
  };

  const signIn =
    who === null ? (
      <p class="welcome-action">
        <a class="ds-button" href={href({ view: 'sign-in', returnTo: null, loginError: null })} data-testid="app-invite-sign-in">
          {t('invite.sign-in')}
        </a>
      </p>
    ) : (
      <p class="welcome-action">
        <a class="ds-button" href={BASE} data-testid="app-invite-home">
          {t('invite.home')}
        </a>
      </p>
    );

  return (
    <>
      {read.state === 'loading' && <Loading />}
      {read.state === 'refused' && (
        <div class="view">
          <p role="alert" class="state-error" data-testid="app-invite-refused">
            {read.message}
          </p>
          {signIn}
        </div>
      )}
      {read.state === 'failed' && (
        <div role="alert" class="state-error">
          <p>{read.message}</p>
          <Button testId="app-invite-retry" onClick={() => setAttempt((n) => n + 1)}>
            {t('state.retry')}
          </Button>
        </div>
      )}
      {read.state === 'ready' &&
        (!passkeysSupported() ? (
          <p role="alert" class="state-error">
            {t('invite.unsupported')}
          </p>
        ) : (
          <div class="view">
            <p class="welcome-lead" data-testid="app-invite-who">
              {read.invitation.invitedBy === null
                ? t('invite.text.admin', { name: read.invitation.name, server: location.host, email: read.invitation.email })
                : t('invite.text', { name: read.invitation.name, inviter: read.invitation.invitedBy, server: location.host, email: read.invitation.email })}
            </p>
            <p class="view-text welcome-note" data-testid="app-invite-note">
              {t('invite.note', { when: when(read.invitation.expiresAt) })}
            </p>
            {who !== null && (
              <p class="view-text" data-testid="app-invite-signed-in">
                {t('invite.signed-in', { who, email: read.invitation.email })}
              </p>
            )}
            {error !== null && (
              <p role="alert" class="state-error">
                {error}
              </p>
            )}
            {who !== null ? (
              <p class="welcome-action">
                <Button variant="primary" busy={signingOut} testId="app-invite-sign-out" onClick={leave}>
                  {t('invite.sign-out', { who })}
                </Button>
              </p>
            ) : user.state === 'loading' ? (
              <Loading />
            ) : (
              <p class="welcome-action">
                <Button variant="primary" icon={keyRound} busy={busy} testId="app-invite-accept" onClick={accept}>
                  {t('invite.accept')}
                </Button>
              </p>
            )}
          </div>
        ))}
    </>
  );
}
