// The app's ticket source: a launch (`launch_create`, as the signed-in
// user) with the browser's key, which the server redeems in the same request, for each attachment
// an element asks for: one round trip before the session's connection, where a launch and then
// its redeem (`ticket_redeem`) were two. Failures become `TicketError`s with the library's codes,
// so its retry rules hold.
//
// No DOM and no value from @salsa/client (its bundle may touch browser globals when imported): the
// caller hands over the `TicketError` class to throw.

import { ApiError, type Api, type LaunchRequest } from '@salsa/api';
import type { Ticket, TicketRequest, TicketSource } from '@salsa/client';

/** `TicketError`'s constructor. */
export type TicketErrorClass = new (code: string, message?: string) => Error;

/** The operation the source calls. */
export type LaunchApi = Pick<Api, 'launchCreate'>;

function launchOf(request: TicketRequest, unlisted: boolean): LaunchRequest {
  switch (request.kind) {
    case 'open':
      return { target: request.target };
    case 'join':
      // An admin's unlisted watch (invisible monitoring) asks at each join; its resumes keep it.
      return unlisted ? { join: request.session, unlisted: true } : { join: request.session };
    case 'resume':
      return { resume: request.session, viewer: request.viewer };
  }
}

/** Resolves once the browser is signed in again; rejects as the signal aborts (signed-in.ts). */
export type WhenSignedIn = (signal: AbortSignal) => Promise<void>;

/**
 * The source. `signedOut` is told, with the request, when the launch finds the browser signed out
 * (an open or a join: its tab closes and the view goes to sign-in). A resume that finds it signed out (a sign-out
 * in another tab, or the sign-in's expiry, detached the session) waits for `whenSignedIn`, then
 * launches again: signed in again, the same person's session goes on where it was. With no
 * `whenSignedIn`, it fails as an open or a join does. With `unlisted`, a join is an admin's unlisted
 * watch (invisible monitoring).
 *
 * | The failure | `TicketError` code |
 * |---|---|
 * | `launch_create` 404 | `unknown_target` for an open, `unknown_session` for a join or a resume |
 * | `launch_create` 401 | `unauthenticated` |
 * | `launch_create` 403 `step_up_required` (an admin's watch needs their passkey, and the app's ask for it was declined: step-up.ts) | `step_up_required` |
 * | `launch_create` 503 `busy` | `busy` |
 * | `launch_create` 503 `store_away` (the server's store is away) | `store_away` |
 * | anything else, an answer with no ticket included | `launch_failed` |
 *
 * An aborted call rejects as it is.
 */
export function ticketSource(
  api: LaunchApi,
  TicketError: TicketErrorClass,
  signedOut: (request: TicketRequest) => void = () => {},
  whenSignedIn: WhenSignedIn | null = null,
  unlisted = false,
): TicketSource {
  return async (request, signal) => {
    let answer: Ticket | null;
    for (;;) {
      try {
        ({ ticket: answer } = await api.launchCreate({ ...launchOf(request, unlisted), jwk: request.jwk }, { signal }));
        break;
      } catch (e) {
        if (signal.aborted || !(e instanceof ApiError)) throw failure(e, TicketError, signal);
        if (e.status === 404) throw new TicketError(request.kind === 'open' ? 'unknown_target' : 'unknown_session', e.detail);
        if (e.status === 401) {
          signedOut(request);
          if (request.kind !== 'resume' || whenSignedIn === null) throw new TicketError('unauthenticated', e.detail);
          await whenSignedIn(signal);
          continue;
        }
        if (e.code === 'busy' || e.code === 'store_away' || e.code === 'step_up_required') throw new TicketError(e.code, e.detail);
        throw new TicketError('launch_failed', e.detail);
      }
    }
    if (!answer) throw new TicketError('launch_failed');
    // A ticket to the session's node's own URL has the instance's beside it.
    const ticket: Ticket = { ticket: answer.ticket, url: answer.url, fallback_url: answer.fallback_url ?? null, edge: answer.edge, webtransport: answer.webtransport };
    return ticket;
  };
}

/** Anything else: `launch_failed`, unless the call was aborted. */
function failure(e: unknown, TicketError: TicketErrorClass, signal: AbortSignal): unknown {
  if (signal.aborted) return e;
  return new TicketError('launch_failed', e instanceof Error ? e.message : String(e));
}
