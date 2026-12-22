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
 * request replaces this one. The function's `dialAhead` property, if it has one (a string): where
 * the host expects the tickets to go (a ticket's `url`, `wss://AUTHORITY/swp`) when they'll offer no
 * WebTransport the session would race. The session dials that URL over WSS at each launch while
 * the ticket is asked; the ticket goes on that connection if it names the URL and the session would
 * dial WSS alone, and otherwise it is closed unused. */
export type TicketSource = (request: TicketRequest, signal: AbortSignal) => Promise<Ticket>;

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
