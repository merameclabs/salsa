// The iframe page at Guacamole's addresses: /guacamole/, where an
// application that framed Guacamole, and signs its users in with Guacamole's encrypted JSON,
// points its frame (`#/client/ID?token=TOKEN`, `#/?token=TOKEN`, or `data=BLOB` in place of the
// token). The page reads the address (guacamole-address.ts), takes the credential out of it, and
// posts the token to `api/tokens` as Guacamole's own page does (the blob first, for `data`): the
// answer's `authToken` is the sign-in's session, which the page holds in memory where a browser at
// the top level holds Salsa's cookie, so that it needs no third-party cookie. It opens the
// connection the address names, or the one, or lists several; each ticket is a launch as the
// sign-in (`Authorization: Guacamole SESSION`, which `launch_create` alone takes) and its redeem.
// The session's end, the sign-in's expiry among its causes, is a plain end, never Salsa's sign-in
// page; a connection that never opened says why. A new address in the hash (an application that
// points its frame at another client, or gives it a new token) is followed as Guacamole's page
// follows it: the credential taken out, and what it names opened in place of what was shown. Who
// may frame it is the page's `frame-ancestors`: `[embed] origins`.

import { createApi, guacamoleTokens } from '@salsa/api';
import { TicketError, type TicketSource } from '@salsa/client';
import type { SalsaDesktopElement, SalsaTerminalElement } from '@salsa/elements';

import { ticketSource } from '../tickets.ts';
import { type Connection, type GuacamoleAddress, choose, guacamoleAddress, withoutCredential } from './guacamole-address.ts';
import { type FrameMessageKey, t, why } from './messages/en.ts';
import { noticeElement } from './notice.ts';
import { elementFor } from './protocol.ts';

/** What stops the listeners of what the page shows, so that a replaced element's late events
 * say nothing. */
let showing = new AbortController();

/** The page's one child of `body`, in place of what it showed (whose session ends as it goes);
 * the signal its listeners take. */
function show(node: Element): AbortSignal {
  showing.abort();
  showing = new AbortController();
  document.body.replaceChildren(node);
  return showing.signal;
}

/** A plain message, the page's whole content: the frame's one line (notice.ts), with `again`
 * as its one action (`action` its label), if any. */
function say(key: FrameMessageKey, params: Readonly<Record<string, string>> = {}, action: FrameMessageKey | null = null, again: () => void = () => {}): void {
  show(noticeElement({ text: t(key, params), action, busy: key === 'guacamole.opening', over: false }, again));
}

/** The ticket source of the sign-in `session`: the app's (a launch that is redeemed at once),
 * with the session as the launch's credential in place of the cookie. */
function ticketsOf(session: string): TicketSource {
  const signedIn = createApi({ authorization: `Guacamole ${session}` });
  return ticketSource({ launchCreate: signedIn.launchCreate.bind(signedIn) }, TicketError);
}

/** Opens `connection` in the element its kind takes, filling the page; its end is a plain one. */
function open(session: string, connection: Connection): void {
  const which = elementFor(connection.kind);
  const element: SalsaTerminalElement | SalsaDesktopElement = document.createElement(which === 'terminal' ? 'salsa-terminal' : 'salsa-desktop');
  if (connection.kind === 'rdp') (element as SalsaDesktopElement).protocol = 'rdp';
  element.assets = __SALSA_CLIENT_ASSETS__;
  element.target = connection.target;
  element.tickets = ticketsOf(session);
  let opened = false;
  const signal = show(element);
  element.addEventListener(
    'salsa-status',
    () => {
      const { status, error } = element.status;
      if (status === 'open') opened = true;
      if (status !== 'closed' && status !== 'error') return;
      // A session that was open ends plainly, whatever ended it (a disconnect, the sign-in's
      // expiry); one that never opened says why, from the status's code (its `salsa-error` comes
      // after this event). Removing the element ends what is left of it.
      // Either way the one thing to do is to open it again, as the same sign-in.
      const again = () => open(session, connection);
      if (!opened && error !== null) say('frame.failed', { why: why(error) }, 'frame.retry', again);
      else say('frame.ended', {}, 'frame.reconnect', again);
    },
    { signal },
  );
  element.connect();
  element.focus();
}

/** The list of several connections: each a button that opens it. */
function list(session: string, connections: Readonly<Record<string, Connection>>, names: readonly string[]): void {
  const nav = document.createElement('nav');
  nav.className = 'guacamole-list';
  const heading = document.createElement('h1');
  heading.textContent = t('guacamole.connections');
  nav.append(heading);
  for (const name of names) {
    const button = document.createElement('button');
    button.type = 'button';
    button.textContent = name;
    button.addEventListener('click', () => open(session, connections[name]!));
    nav.append(button);
  }
  show(nav);
  nav.querySelector('button')?.focus();
}

/** The sign-in the page holds: its session, its connections, and those Salsa refused at it with
 * why (when the page posted the blob itself). */
interface SignIn {
  readonly session: string;
  readonly connections: Readonly<Record<string, Connection>>;
  readonly refused: Readonly<Record<string, string>>;
}

/** The sign-in of the address's credential, by `api/tokens` at `tokens` (the blob first, for
 * `data`), or the message that says why there is none. */
async function signIn(tokens: string, address: GuacamoleAddress): Promise<SignIn | FrameMessageKey> {
  let token = address.token;
  let refused: Readonly<Record<string, string>> = {};
  if (token === null && address.data !== null) {
    const made = await guacamoleTokens(tokens, { data: address.data });
    if (made === null) return 'guacamole.sign-in-refused';
    token = made.authToken;
    refused = made.salsa.refused ?? {};
  }
  if (token === null) return 'guacamole.no-token';
  const signedIn = await guacamoleTokens(tokens, { token });
  if (signedIn === null) return 'guacamole.sign-in-refused';
  const connections: Record<string, Connection> = {};
  for (const [name, { target, kind }] of Object.entries(signedIn.salsa.connections)) {
    if (kind !== undefined) connections[name] = { target, kind };
  }
  return { session: signedIn.authToken, connections, refused };
}

/** The sign-in the page holds, in memory alone; null before one. */
let held: SignIn | null = null;
/** How many times the page has read its address, so that a sign-in an earlier reading still
 * waits for shows nothing once the address has changed again. */
let readings = 0;

/** What the page's address names, opened: a credential in it signs in afresh, in place of the
 * sign-in the page held; without one, the connection is the held sign-in's. */
async function follow(): Promise<void> {
  const reading = ++readings;
  const address = guacamoleAddress(location);
  history.replaceState(null, '', withoutCredential(address, location.href));
  if (address.token !== null || address.data !== null) {
    held = null;
    say('guacamole.opening');
    // `api/tokens` under the page's own address: `/guacamole/api/tokens`.
    const made = await signIn(new URL('api/tokens', location.href).pathname, address);
    if (reading !== readings) return;
    if (typeof made === 'string') return say(made);
    held = made;
  }
  if (held === null) return say('guacamole.no-token');
  const chosen = choose(address.client, held.connections, held.refused);
  if ('open' in chosen) open(held.session, held.connections[chosen.open]!);
  else if ('list' in chosen) list(held.session, held.connections, chosen.list);
  else say(chosen.refused.key, chosen.refused.params);
}

/** The page at /guacamole/: what its address names, opened, and again at each change of its hash. */
export async function guacamole(): Promise<void> {
  window.addEventListener('hashchange', () => void follow());
  await follow();
}
