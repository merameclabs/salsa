// Tickets from the host: the library never calls Salsa's HTTP
// API. For each attachment (an open, a join, each resume after a drop) it asks its host's
// `TicketSource`, and connects wherever the ticket's `url` says. Salsa's own page's source posts
// its launch and redeem; an embedder's asks its own backend, which asks Salsa's agent API.

/** The browser's public proof-of-possession key, as the ticket's `cnf` binds it. */
export interface PublicJwk {
  readonly kty: 'EC';
  readonly crv: 'P-256';
  readonly x: string;
  readonly y: string;
}

/** What the library asks its host for: one ticket per attachment. */
export type TicketRequest =
  | { readonly kind: 'open'; readonly target: string; readonly jwk: PublicJwk }
  | { readonly kind: 'join'; readonly session: string; readonly jwk: PublicJwk }
  | { readonly kind: 'resume'; readonly session: string; readonly viewer: string; readonly jwk: PublicJwk };

/** A ticket, as `POST /api/v1/embed/tickets` answers it. */
export interface Ticket {
  readonly ticket: string;
  /** `wss://AUTHORITY/swp` (`ws://` from Salsa on plain `http://localhost`); WebTransport is the
   * same URL with `https:`. */
  readonly url: string;
  /** Beside a `url` that names the session's node's own URL, the instance's
   * (`wss://AUTHORITY/swp`), where the session connects over WSS when it can't reach that one
   * (`FALLBACK_DELAY_MS`). */
  readonly fallback_url?: string | null;
  readonly edge: string;
  readonly webtransport: { readonly certificate_hashes: readonly string[] } | null;
}

/** Asks the host for a ticket. `signal` aborts when the session closes, is disposed, or a newer
 * request replaces this one. The function's `dialAhead` property, if it has one (a string, or a
 * `DialAhead`): where the host expects the tickets to go. The session connects there at each
 * launch while the ticket is asked, as it would with such a ticket; the ticket goes on that
 * connection if it names the same URL and the same WebTransport, and otherwise it is closed
 * unused, having sent nothing. */
export type TicketSource = (request: TicketRequest, signal: AbortSignal) => Promise<Ticket>;

/** Where a host expects its tickets to go (a `TicketSource`'s `dialAhead`): a ticket's `url`
 * (`wss://AUTHORITY/swp`), and its `webtransport`: the certificate hashes the tickets will offer
 * (the session then races WebTransport and WSS there, as it does with a ticket), or null or absent
 * when they'll offer none (it dials WSS alone). A string is the URL, with no WebTransport. */
export interface DialAhead {
  readonly url: string;
  readonly webtransport?: { readonly certificate_hashes: readonly string[] } | null;
}

/** `value` as where to dial ahead: its URL as `URL` writes it, and its 64-hex hashes; null for
 * anything else, or a URL the connection may not dial (`dialable`). */
export function checkDialAhead(value: unknown): { url: string; hashes: string[] } | null {
  const url = typeof value === 'string' ? value : typeof value === 'object' && value !== null ? (value as { url?: unknown }).url : null;
  if (typeof url !== 'string') return null;
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (!dialable(parsed)) return null;
  const list = typeof value === 'object' && value !== null ? ((value as DialAhead).webtransport?.certificate_hashes ?? []) : [];
  if (!Array.isArray(list) || !list.every((h): h is string => typeof h === 'string' && HASH.test(h))) return null;
  return { url: parsed.href, hashes: [...list] };
}

/** What a ticket source throws for a refusal it can name; `code` becomes the session's error. */
export class TicketError extends Error {
  readonly code: string;

  constructor(code: string, message?: string) {
    super(message ?? code);
    this.name = 'TicketError';
    this.code = code;
  }
}

/** The longest ticket the edge takes (`MAX_TICKET_LEN`), in bytes. */
export const MAX_TICKET_BYTES = 4096;

/** A ticket that passed `checkTicket`: what the connection dials and sends. */
export interface CheckedTicket {
  ticket: string;
  url: string;
  /** `fallback_url`, or null. */
  fallback: string | null;
  edge: string;
  hashes: string[];
}

const HASH = /^[0-9a-f]{64}$/;

/** The hosts a `ws:` ticket URL may name, as `URL.hostname` writes them. */
const LOOPBACK = new Set(['localhost', '127.0.0.1', '[::1]']);

/** Whether `url` is a URL the connection dials: `wss:`; or `ws:` to a loopback host from a page
 * served over plain `http:`, as Salsa's quick start serves `http://localhost` (a secure context,
 * with nothing beyond the machine on the way). An `https:` page never gets a `ws:` URL. */
export function dialable(url: URL, page: { readonly protocol?: string } | undefined = globalThis.location): boolean {
  if (url.protocol === 'wss:') return true;
  return url.protocol === 'ws:' && page?.protocol === 'http:' && LOOPBACK.has(url.hostname);
}

/** `value` as a ticket the connection can use, or null: `ticket` a string of at most 4,096
 * bytes, `url` a URL it may dial (`dialable`), `fallback_url` absent, null or one too, `edge` a
 * string, and `webtransport` null or 64-hex hashes. */
export function checkTicket(value: unknown): CheckedTicket | null {
  if (typeof value !== 'object' || value === null) return null;
  const { ticket, url, edge, webtransport, fallback_url: fallbackUrl } = value as Record<string, unknown>;
  if (typeof ticket !== 'string' || ticket === '' || new TextEncoder().encode(ticket).length > MAX_TICKET_BYTES) {
    return null;
  }
  if (typeof url !== 'string' || typeof edge !== 'string') return null;
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (!dialable(parsed)) return null;
  let fallback: string | null = null;
  if (fallbackUrl !== null && fallbackUrl !== undefined) {
    if (typeof fallbackUrl !== 'string') return null;
    try {
      const other = new URL(fallbackUrl);
      if (!dialable(other)) return null;
      fallback = other.href;
    } catch {
      return null;
    }
  }
  let hashes: string[] = [];
  if (webtransport !== null && webtransport !== undefined) {
    const list = (webtransport as { certificate_hashes?: unknown }).certificate_hashes;
    if (typeof webtransport !== 'object' || !Array.isArray(list)) return null;
    if (!list.every((h): h is string => typeof h === 'string' && HASH.test(h))) return null;
    hashes = [...list];
  }
  return { ticket, url: parsed.href, fallback, edge, hashes };
}

/** The longest a ticket asked ahead of its `Open` (a session's `open()`: `Link.launchAhead`,
 * `SwpConnection.launchAhead`) waits for it: after that it is given up, and the `Open` launches
 * anew. An `Open` follows in a few tens of milliseconds, once the page knows what it can draw; a
 * ticket lives a minute. */
export const LAUNCH_AHEAD_MS = 5000;
