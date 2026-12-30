// The sign-in module: the only code of
// the app that names the sign-in routes, which `api/openapi.json`'s description names too:
// `GET /auth/methods`, `GET /auth/oidc/start` (with `return_to`), `POST /auth/passkey/start` and
// `/auth/passkey/finish`, first run's `POST /auth/setup/start` and `/auth/setup/finish`, an
// invitation's `POST /auth/invite/start` and `/auth/invite/finish`, an admin's
// step-up's `POST /auth/step-up/start` and `/auth/step-up/finish`, and
// `POST /auth/logout`. Everything else the app asks of the server is an operation of the document,
// through @salsa/api.

import { stampSignOut } from './kept.ts';
import { BASE, returnTo } from './routes.ts';
import { createPasskey, getPasskey } from './webauthn.ts';

/** Which sign-ins the server has: an identity provider, and first run open. */
export interface SignInMethods {
  readonly oidc: boolean;
  readonly first_run: boolean;
}

/** A sign-in route's refusal: its status, and the server's code and words when it gave them. */
export class SignInError extends Error {
  readonly status: number;
  readonly code: string | null;
  constructor(status: number, code: string | null, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

async function refusal(response: Response): Promise<SignInError> {
  let code: string | null = null;
  let message = `${response.status}`;
  try {
    const body = (await response.json()) as { error?: { code?: string; message?: string } };
    code = body.error?.code ?? null;
    message = body.error?.message ?? message;
  } catch {
    // Not the envelope (a 503's text): the status says enough.
  }
  return new SignInError(response.status, code, message);
}

async function post(path: string, body: unknown): Promise<Response> {
  const response = await fetch(path, {
    method: 'POST',
    credentials: 'same-origin',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!response.ok) throw await refusal(response);
  return response;
}

/** A ceremony's start: its id and the options for WebAuthn. */
interface Started {
  readonly ceremony: string;
  readonly publicKey: Record<string, unknown>;
}

/** `GET /auth/methods`. */
export async function signInMethods(): Promise<SignInMethods> {
  const response = await fetch('/auth/methods', { credentials: 'same-origin' });
  if (!response.ok) throw await refusal(response);
  const body = (await response.json()) as SignInMethods;
  return { oidc: body.oidc === true, first_run: body.first_run === true };
}

/** The identity provider's sign-in, coming back to `back` (a path under /app/; else /app/). */
export function signInHref(back: string | null): string {
  const path = (back === null ? null : returnTo(back)) ?? BASE;
  return `/auth/oidc/start?${new URLSearchParams({ return_to: path })}`;
}

/** A passkey's sign-in: the options, the browser's assertion, then the finish, which sets the cookie. */
export async function signInWithPasskey(): Promise<void> {
  const started = (await (await post('/auth/passkey/start', {})).json()) as Started;
  const credential = await getPasskey(started.publicKey);
  await post('/auth/passkey/finish', { ceremony: started.ceremony, credential });
}

/** An admin's step-up: the options for the person's own passkeys, the browser's
 * assertion, then the finish, which marks this sign-in session. False when the person has no
 * passkey (the start's 403); a failed assertion or finish throws. */
export async function stepUpWithPasskey(): Promise<boolean> {
  let started: Started;
  try {
    started = (await (await post('/auth/step-up/start', {})).json()) as Started;
  } catch (e) {
    if (e instanceof SignInError && e.status === 403) return false;
    throw e;
  }
  const credential = await getPasskey(started.publicKey);
  await post('/auth/step-up/finish', { ceremony: started.ceremony, credential });
  return true;
}

/** First run: the code, the email and the name, a new passkey, then the finish, which signs the new
 * admin in. A refusal of the start is a `SignInError` whose message names its field. */
export async function completeFirstRun(code: string, email: string, name: string): Promise<void> {
  const started = (await (await post('/auth/setup/start', { code, email, name })).json()) as Started;
  const credential = await createPasskey(started.publicKey);
  await post('/auth/setup/finish', { ceremony: started.ceremony, credential });
}

/** An invitation, as its link's start reads it: who it invites, and a passkey registration's
 * ceremony for the account it makes. */
export interface StartedInvitation {
  readonly email: string;
  readonly name: string;
  readonly expiresAt: string;
  /** The admin who made it: their name, else their email; null if they are gone. */
  readonly invitedBy: string | null;
  readonly ceremony: Started;
}

/** An invitation's link: who it invites, with a ceremony for its passkey. A code that is no live
 * invitation's, or one that can't be used (its email has an account, its admin no longer is one),
 * is a `SignInError` 404 whose message says why. */
export async function startInvitation(code: string): Promise<StartedInvitation> {
  const body = (await (await post('/auth/invite/start', { code })).json()) as Started & { email: string; name: string; expires_at: string; invited_by?: string | null };
  return {
    email: body.email,
    name: body.name,
    expiresAt: body.expires_at,
    invitedBy: body.invited_by ?? null,
    ceremony: { ceremony: body.ceremony, publicKey: body.publicKey },
  };
}

/** Uses the invitation: its start asked again, so that a link withdrawn, used or blocked since the
 * page read it is refused before the browser makes a passkey; then a new passkey, and the finish,
 * which signs the person in. */
export async function acceptInvitation(code: string): Promise<void> {
  const fresh = await startInvitation(code);
  const credential = await createPasskey(fresh.ceremony.publicKey);
  await post('/auth/invite/finish', { ceremony: fresh.ceremony.ceremony, credential });
}

/** Signs out: the session ends, and its cookie is cleared. A browser already signed out is too. */
export async function signOut(): Promise<void> {
  stampSignOut();
  const response = await fetch('/auth/logout', { method: 'POST', credentials: 'same-origin' });
  if (!response.ok && response.status !== 401) throw new Error(`sign-out answered ${response.status}`);
}
