// A page's ticket request as Salsa takes it (`embed_ticket`): what an embedder's backend does
// between the two, in one place.

import type { EmbedTicketRequest } from '@salsa/api';

import { SalsaError, isObject } from './errors.ts';

/** Who a page's ticket is for, and what it may reach. */
export interface TicketOptions {
  /** Your user: the audit log and the recording name them. */
  readonly user: string;
  /** The targets this user may open. */
  readonly targets: readonly string[];
  /** The sessions of your agents' runs that this user may watch: none by default. */
  readonly watch?: readonly string[];
  /** Those this user may watch and take over too: the page has the keyboard and pointer once you
   * call `agentSessionLease(session, {op: 'take_over', viewer})` for it. None by default. */
  readonly takeOver?: readonly string[];
  /** One of the principal's roles: the ticket then reaches only what that role does. */
  readonly role?: string;
}

/** `request`, a page's `TicketRequest` (@salsa/client), as `embed_ticket`'s body; or `forbidden`
 * for what `options` doesn't allow, and `invalid_request` for what isn't one. */
export function ticketBody(request: unknown, options: TicketOptions): EmbedTicketRequest {
  const asked = isObject(request) ? request : {};
  const { kind, target, session, viewer, jwk } = asked;
  const who = { user: options.user, ...(options.role === undefined ? {} : { role: options.role }), jwk };
  const control = options.takeOver?.includes(session as string) === true ? { control: true } : {};
  let shape: Record<string, unknown>;
  if (kind === 'open') {
    if (!options.targets.includes(target as string)) throw new SalsaError('forbidden', `no target ${String(target)} that this page offers`, { status: 403 });
    shape = { target };
  } else if (kind === 'resume') {
    // Salsa holds a resume to the user whose open made the session.
    shape = { resume: session, viewer, ...control };
  } else if (kind === 'join') {
    if (options.watch?.includes(session as string) !== true && control.control !== true) throw new SalsaError('forbidden', 'no such session that this page offers', { status: 403 });
    shape = { view: session, ...control };
  } else {
    throw new SalsaError('invalid_request', "the body isn't a TicketRequest of @salsa/client's", { status: 400 });
  }
  return { ...shape, ...who } as unknown as EmbedTicketRequest;
}
