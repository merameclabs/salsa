// The page's own connection parameters, as the old page reads them: read once,
// from the URL the app was loaded at, and applied to every session the app makes.
//
// - `?transport=webtransport|wss` forces one of the client's transports; anything else is the race.
//   The sessions' elements take it as their `transport`.
// - `?egress=v|rects|passthrough|stills` is the egress each desktop asks for (as
//   the old page's query); anything else is the library's choice. Desktops take it as their
//   `egress`. Join links don't carry it either.
// - `?dev_latency_ms=N` goes to the SWP URL of each ticket, as it is: only a `--dev` server honours
//   it, and a bad value fails there the same way. Join links don't carry either.

import type { DesktopEgress, Ticket, TicketSource, Transport } from '@salsa/client';

const params = new URLSearchParams(location.search);

/** The transport the page forces, or `auto`. */
export const pageTransport: Transport = transportOf(params.get('transport'));

/** The egress the page asks each desktop for, or `auto`. */
export const pageEgress: DesktopEgress = egressOf(params.get('egress'));

/** The page's `?dev_latency_ms=`, or null. */
const devLatency = params.get('dev_latency_ms');

export function transportOf(value: string | null): Transport {
  return value === 'webtransport' || value === 'wss' ? value : 'auto';
}

export function egressOf(value: string | null): DesktopEgress {
  return value === 'v' || value === 'rects' || value === 'passthrough' || value === 'stills' ? value : 'auto';
}

/** `url` with the dev latency in its query, when the page has one. */
export function withLatency(url: string, latency: string | null = devLatency): string {
  if (latency === null) return url;
  return `${url}${url.includes('?') ? '&' : '?'}dev_latency_ms=${encodeURIComponent(latency)}`;
}

/** `tickets`, each ticket's URL with the page's dev latency. */
export function withPageLatency(tickets: TicketSource): TicketSource {
  if (devLatency === null) return tickets;
  return async (request, signal): Promise<Ticket> => {
    const ticket = await tickets(request, signal);
    return { ...ticket, url: withLatency(ticket.url) };
  };
}
