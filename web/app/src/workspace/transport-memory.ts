// What this browser learned of WebTransport to each edge:
// the client's race (transport.md §3) gives WebTransport 250 ms before it starts WSS, and on a
// network that drops UDP every connection paid those 250 ms, with nothing remembered from one to
// the next. The app now remembers, for an hour, an edge whose WebTransport didn't carry the last
// connection that raced it here (it failed, or WSS was ready first), and while it remembers, its
// tickets offer the session no WebTransport: WSS connects at once. The hour over, the next ticket
// offers it again, so the race runs once an hour on such a network, and a network that lets UDP
// through again finds WebTransport within the hour. A race WebTransport wins forgets the edge.
//
// A session whose connection will be WSS alone (the edge's WebTransport is remembered lost) has its connection dialed while its launch and ticket are asked, so that its TLS
// and upgrade overlap them (the library's `dialAhead`).
// Where: the page's own `wss://HOST/swp`, which is where Salsa's tickets go (`ticket_redeem` names
// the authority the API was reached at); a ticket that names another URL (a page's
// `?dev_latency_ms=` adds to it) dials that instead.
//
// It is kept in the browser's storage (`localStorage`, which every tab of the app shares): each
// tab, and each session element, is a new connection. Storage the browser refuses, or a value that
// isn't ours, remembers nothing. A page whose `?transport=` forces one gets none of this
// (`session.tsx`).

import type { SessionStatus, StatusDetail, TicketRequest, TicketSource } from '@salsa/client';

/** Where it is kept: `{"HOST:PORT": the time of the loss, in ms since the epoch}`. */
export const MEMORY_KEY = 'salsa.transport.webtransport-lost';
/** How long a loss is remembered. */
export const REMEMBER_MS = 60 * 60 * 1000;

/** The part of `Storage` this uses. */
export type MemoryStorage = Pick<Storage, 'getItem' | 'setItem'>;

/** What `storage` holds: the text, and the edges whose WebTransport lost within `REMEMBER_MS` of
 * `now`. */
function read(storage: MemoryStorage | null, now: number): { text: string | null; lost: Record<string, number> } {
  let text: string | null = null;
  const lost: Record<string, number> = {};
  try {
    text = storage?.getItem(MEMORY_KEY) ?? null;
    // A value that isn't ours (a number, a list…) names no edge's loss.
    for (const [host, at] of Object.entries(JSON.parse(text ?? '{}') ?? {})) {
      if (typeof at === 'number' && at <= now && now - at < REMEMBER_MS) lost[host] = at;
    }
  } catch {
    // Storage refused, or not JSON: nothing is remembered.
  }
  return { text, lost };
}

/** A session's ticket source with the memory, and what the session tells it. */
export interface RememberingTickets {
  readonly tickets: TicketSource;
  /** The session's status changed: once it is open on the connection the newest ticket made, the
   * race that connection ran (if it ran one) is remembered or forgotten. (Before `open`, the status
   * may still name the transport of the connection before.) */
  status(status: SessionStatus, transport: StatusDetail['transport']): void;
}

/**
 * `tickets`, through the memory in `storage` (null: none). A ticket for an edge whose WebTransport
 * lost within the hour comes without its `webtransport`; any other is as the source gave it, and
 * the transport its connection ends up on (`status`) is remembered: `wss` after a ticket that
 * offered WebTransport is a loss, `webtransport` forgets one. A ticket that offered none teaches
 * nothing. Its `dialAhead` (the library's `TicketSource`'s) is the page's own `wss://HOST/swp` when
 * the session will be WSS alone as it starts: the page's edge is remembered lost.
 */
export function rememberingTickets(
  tickets: TicketSource,
  storage: MemoryStorage | null,
  now: () => number = Date.now,
): RememberingTickets {
  // The edge whose WebTransport the newest ticket offered, until its connection says how it went.
  let raced: string | null = null;
  return {
    tickets: Object.assign(async (request: TicketRequest, signal: AbortSignal) => {
      const ticket = await tickets(request, signal);
      raced = null;
      // The edge it names: its URL's host and port.
      let edge: string;
      try {
        edge = new URL(ticket.url).host;
      } catch {
        return ticket;
      }
      if (!ticket.webtransport?.certificate_hashes.length) return ticket;
      if (read(storage, now()).lost[edge] !== undefined) return { ...ticket, webtransport: null };
      raced = edge;
      return ticket;
    }, { dialAhead: read(storage, now()).lost[location.host] !== undefined ? `${location.origin.replace('http', 'ws')}/swp` : null }),
    status: (status, transport) => {
      if (raced === null || transport === null || status !== 'open') return;
      const edge = raced;
      raced = null;
      const { text, lost } = read(storage, now());
      if (transport === 'webtransport') delete lost[edge];
      else lost[edge] = now();
      // Written when it changed, the losses an hour old dropped.
      const json = JSON.stringify(lost);
      try {
        if (json !== text) storage?.setItem(MEMORY_KEY, json);
      } catch {
        // Storage full or refused: nothing is remembered.
      }
    },
  };
}

/** The page's `localStorage`, or null where reading it throws (storage blocked). */
export function pageStorage(): MemoryStorage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}
