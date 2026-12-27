// What this browser learned of WebTransport to each edge:
// the client's race (transport.md §3) gives WebTransport 250 ms before it starts WSS, and on a
// network that drops UDP every connection paid those 250 ms, with nothing remembered from one to
// the next. The app now remembers, for an hour, an edge whose WebTransport didn't carry the last
// connection that raced it here (it failed, or WSS was ready first), and while it remembers, its
// tickets offer the session no WebTransport: WSS connects at once. The hour over, the next ticket
// offers it again, so the race runs once an hour on such a network, and a network that lets UDP
// through again finds WebTransport within the hour. A race WebTransport wins forgets the edge.
//
// A race is also lost where UDP gets through: one lost packet of WebTransport's handshake is
// enough (on a link that loses 2 % of its packets each way, about one open in six), and the hour
// of WSS alone that followed was the worse transport for exactly such a link, with no race to
// cover a lost SYN (opens of 1.5 to 3.3 s where a raced one takes 0.3). So a loss is checked: the
// page dials the edge's WebTransport once more, by itself, with the ticket's hashes (`reaches`),
// and one that connects within `PROBE_MS` forgets the loss it has just written. It sends nothing
// and is closed as it connects. Where UDP is dropped it never connects, and the loss stands.
//
// A session's connection is made while its launch and ticket are asked, so that its handshakes
// overlap them rather than follow them (the library's `dialAhead`), wherever the app knows how
// the ticket's connection will be made:
// - **WSS alone,** where the edge's WebTransport is remembered lost;
// - **the race with WebTransport,** where the app remembers the certificate hashes the edge's last
//   ticket offered here (`HASHES_KEY`): a session pins its WebTransport to hashes from its ticket,
//   and these are the last ticket's. The ticket that comes says whether they still hold: with other
//   hashes (the edge's certificate changed) or none, the connection made ahead is closed unused,
//   and the ticket's own is made as it always was. Nothing is sent on a connection before its
//   ticket confirms what it was pinned to.
//
// Where: the page's own `wss://HOST/swp`, which is where Salsa's tickets go (`ticket_redeem` names
// the authority the API was reached at); a ticket that names another URL (a page's
// `?dev_latency_ms=` adds to it) dials that instead. A browser that remembers neither (its first
// session at an edge) connects once it has its ticket.
//
// It is kept in the browser's storage (`localStorage`, which every tab of the app shares): each
// tab, and each session element, is a new connection. Storage the browser refuses, or a value that
// isn't ours, remembers nothing. A page whose `?transport=` forces one gets none of this
// (`session.tsx`).

import type { DialAhead, SessionStatus, StatusDetail, TicketRequest, TicketSource } from '@salsa/client';

/** Where it is kept: `{"HOST:PORT": the time of the loss, in ms since the epoch}`. */
export const MEMORY_KEY = 'salsa.transport.webtransport-lost';
/** Where the certificate hashes of each edge's last ticket are kept: `{"HOST:PORT": [HEX]}`. */
export const HASHES_KEY = 'salsa.transport.webtransport-hashes';
/** The most edges whose hashes are kept: the newest. */
export const HASHES_EDGES = 8;
/** How long a loss is remembered. */
export const REMEMBER_MS = 60 * 60 * 1000;

/** How long the check of a lost race has to connect (Chromium gives a handshake that gets no
 * answer four seconds). */
export const PROBE_MS = 3000;

/** Whether WebTransport reaches `url` (`https://HOST/swp`) pinned to `hashes`, by connecting. */
export type Reaches = (url: string, hashes: readonly string[]) => Promise<boolean>;

/** The page's own check, or null where there is no `WebTransport` to try, or it is WebKit's
 * (which the client never races: transport.ts). */
export function pageReaches(): Reaches | null {
  const ctor = (globalThis as { WebTransport?: new (url: string, options: object) => { ready: Promise<unknown>; closed: Promise<unknown>; close(): void } }).WebTransport;
  const agent = globalThis.navigator?.userAgent ?? '';
  if (ctor === undefined || (/AppleWebKit\//.test(agent) && !/(Chrome|Chromium)\//.test(agent))) return null;
  return (url, hashes) =>
    new Promise((resolve) => {
      let session: { ready: Promise<unknown>; closed: Promise<unknown>; close(): void };
      try {
        session = new ctor(url, {
          requireUnreliable: true,
          allowPooling: false,
          serverCertificateHashes: hashes.map((hash) => ({ algorithm: 'sha-256', value: Uint8Array.from(hash.match(/../g) ?? [], (byte) => parseInt(byte, 16)) })),
        });
      } catch {
        resolve(false);
        return;
      }
      const end = (reached: boolean) => {
        clearTimeout(timer);
        resolve(reached);
        try {
          session.close();
        } catch {
          // Already closed.
        }
      };
      const timer = setTimeout(() => end(false), PROBE_MS);
      session.closed.catch(() => {});
      session.ready.then(() => end(true), () => end(false));
    });
}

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

const HASH = /^[0-9a-f]{64}$/;

/** The certificate hashes `storage` holds, by edge, the newest last: a value that isn't ours
 * names none. */
function readHashes(storage: MemoryStorage | null): { text: string | null; hashes: Record<string, string[]> } {
  let text: string | null = null;
  const hashes: Record<string, string[]> = {};
  try {
    text = storage?.getItem(HASHES_KEY) ?? null;
    for (const [host, list] of Object.entries(JSON.parse(text ?? '{}') ?? {})) {
      if (Array.isArray(list) && list.length > 0 && list.length <= 4 && list.every((h) => typeof h === 'string' && HASH.test(h))) {
        hashes[host] = list as string[];
      }
    }
  } catch {
    // Storage refused, or not JSON: nothing is remembered.
  }
  return { text, hashes };
}

/** Remembers the hashes `edge`'s ticket offered (none: forgets the edge's), written when changed. */
function keepHashes(storage: MemoryStorage | null, edge: string, offered: readonly string[]): void {
  const { text, hashes } = readHashes(storage);
  delete hashes[edge];
  if (offered.length > 0) hashes[edge] = [...offered];
  const kept = Object.fromEntries(Object.entries(hashes).slice(-HASHES_EDGES));
  const json = JSON.stringify(kept);
  try {
    if (json !== (text ?? '{}')) storage?.setItem(HASHES_KEY, json);
  } catch {
    // Storage full or refused: nothing is remembered.
  }
}

/** Where the page's sessions are connected ahead of their tickets, if the app knows how: the
 * page's own `wss://HOST/swp`, over WSS alone when the edge's WebTransport is remembered lost,
 * else racing WebTransport pinned to the hashes its last ticket offered; null when it remembers
 * neither. */
function dialAheadOf(storage: MemoryStorage | null, now: number): string | DialAhead | null {
  const url = `${location.origin.replace('http', 'ws')}/swp`;
  if (read(storage, now).lost[location.host] !== undefined) return url;
  const hashes = readHashes(storage).hashes[location.host];
  return hashes === undefined ? null : { url, webtransport: { certificate_hashes: hashes } };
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
 * nothing. Each ticket's certificate hashes are remembered for its edge (`HASHES_KEY`), as the
 * edge offered them. Its `dialAhead` (the library's `TicketSource`'s) is the page's own
 * `wss://HOST/swp`, as the session starts: over WSS alone when the page's edge is remembered lost,
 * with the hashes remembered for it otherwise (`dialAheadOf`). A loss is checked with `reaches`
 * (null: never): WebTransport that connects to the edge after all forgets it.
 */
export function rememberingTickets(
  tickets: TicketSource,
  storage: MemoryStorage | null,
  now: () => number = Date.now,
  reaches: Reaches | null = null,
): RememberingTickets {
  // The edge whose WebTransport the newest ticket offered, and the hashes it offered, until its
  // connection says how it went.
  let raced: { edge: string; hashes: readonly string[] } | null = null;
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
      keepHashes(storage, edge, ticket.webtransport?.certificate_hashes ?? []);
      if (!ticket.webtransport?.certificate_hashes.length) return ticket;
      if (read(storage, now()).lost[edge] !== undefined) return { ...ticket, webtransport: null };
      raced = { edge, hashes: ticket.webtransport.certificate_hashes };
      return ticket;
    }, { dialAhead: dialAheadOf(storage, now()) }),
    status: (status, transport) => {
      if (raced === null || transport === null || status !== 'open') return;
      const { edge, hashes } = raced;
      raced = null;
      const at = now();
      // Written when it changed, the losses an hour old dropped.
      const learn = (change: (lost: Record<string, number>) => void) => {
        const { text, lost } = read(storage, now());
        change(lost);
        const json = JSON.stringify(lost);
        try {
          if (json !== text) storage?.setItem(MEMORY_KEY, json);
        } catch {
          // Storage full or refused: nothing is remembered.
        }
      };
      if (transport === 'webtransport') {
        learn((lost) => delete lost[edge]);
        return;
      }
      learn((lost) => (lost[edge] = at));
      // Lost to a dropped packet, or to a network that drops them all? One that connects now
      // forgets this loss (a newer one, another session's, is that session's to check).
      void reaches?.(`https://${edge}/swp`, hashes).then((reached) => {
        if (reached) learn((lost) => lost[edge] === at && delete lost[edge]);
      });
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
