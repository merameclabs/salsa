// The iframe page's messages: what a host posts to the frame, and
// what the frame posts back. The frame takes a message only from its parent window, and answers to
// the origin that sent it; its `frame-ancestors` (crates/salsa-edge/src/embed/frame.rs) has made
// sure that parent is a page of an origin `[embed] origins` lists.
//
// The host → the frame:
// - `{type: 'salsa:hello'}`: the frame answers it with
//   `salsa:ready`. The frame's own `salsa:ready` goes once, as its script runs, which can be before
//   the host listens (a host's deferred script, after a reload that took the frame from the
//   cache); so a host posts `hello` once it listens, and takes the first `ready` it hears;
// - `{type: 'salsa:open', target, kind}`: opens the target (`kind` is the target's: `ssh` in a
//   terminal, `vnc` or `rdp` in a desktop), in place of what the frame showed;
// - `{type: 'salsa:play', recording, kind}`: plays the recording (`terminal`, `desktop` or `agent`);
// - `{type: 'salsa:watch', session}`: watches `session`,
//   the desktop of a run the host's backend started, in a desktop that `join()`s it (a live view:
//   it sees the desktop and never acts on it), in place of what the frame showed; its ticket
//   request is a `join`, which the host's backend turns into a view ticket. Nothing changes when
//   the frame already watches that session and the watch hasn't ended;
// - `{type: 'salsa:close'}`: closes it, and shows nothing;
// - `{type: 'salsa:theme', properties}`: the host's theme, `{'--salsa-NAME': value}`
//   for the custom properties the embedder's guide lists, set on the frame's page in place of the
//   last theme it sent. The box's colour and an open terminal's or a playing recording's colours
//   change at once. An entry that isn't one (a name the guide doesn't list or that isn't a `--salsa-`
//   property's, a value that isn't a short string) is ignored by itself, with a warning in the
//   frame's console that names it; the others are taken;
// - `{type: 'salsa:ticket', id, ticket}` or `{type: 'salsa:ticket', id, error: {code, message}}`:
//   the answer to the frame's ticket request `id`, the ticket as `POST /api/v1/embed/tickets`
//   answered it;
// - `{type: 'salsa:bytes', id, status, body, contentType}`: the answer to the frame's request `id`
//   for a recording's bytes, `body` an ArrayBuffer (or null when `status` isn't 200).
//
// The frame → the host:
// - `{type: 'salsa:ready'}`, once it listens (to any origin: it says nothing more), and in answer
//   to each `salsa:hello`;
// - `{type: 'salsa:ticket-request', id, request}`: a `TicketRequest` of the session's;
// - `{type: 'salsa:bytes-request', id, recording, format, fromMs}`: the player's `RecordingSource`
//   request (`format` `records` or `cast`);
// - `{type: 'salsa:status', element, status, session, error, path}`: the element's state at each change
//   (`element` `terminal`, `desktop` or `player`; a player's `status` is its state, its `session`
//   the recording; `path` the session's, `direct` or `fallback` when its ticket named its node's
//   own URL, else null), and `status` `closed` when the frame stops showing it (`salsa:close`, or an
//   open, a play or a watch in its place), whatever its kind;
// - `{type: 'salsa:lease', session, state, request}`: a watched session's lease, at its first and
//   at each change (the element's `salsa-lease`): who acts on it (`state` `agent`, `paused` or
//   `person`), and the agent's open request for a person (`{kind, reason}`, its reason the agent's
//   untrusted words) or null.

/** The element a target of `kind` opens in. */
export type SessionElement = 'terminal' | 'desktop';

/** The elements the frame shows. */
export type FrameElement = SessionElement | 'player';

/** What the frame posts when it stops showing `element` (of `session`, or a player's recording):
 * removing an element ends its session without an event of the element's own. */
export function closedStatus(element: FrameElement, session: string | null) {
  return { type: 'salsa:status', element, status: 'closed', session, error: null, path: null } as const;
}

export type HostMessage =
  | { readonly type: 'salsa:hello' }
  | { readonly type: 'salsa:open'; readonly target: string; readonly kind: 'ssh' | 'vnc' | 'rdp' }
  | { readonly type: 'salsa:play'; readonly recording: string; readonly kind: 'terminal' | 'desktop' | 'agent' }
  | { readonly type: 'salsa:watch'; readonly session: string }
  | { readonly type: 'salsa:close' }
  | {
      readonly type: 'salsa:theme';
      readonly properties: Readonly<Record<string, string>>;
      /** The names of the entries that weren't a property and a short string, left out of
       * `properties`. */
      readonly ignored: readonly string[];
    }
  | { readonly type: 'salsa:ticket'; readonly id: number; readonly ticket: unknown; readonly error: null }
  | { readonly type: 'salsa:ticket'; readonly id: number; readonly ticket: null; readonly error: { readonly code: string; readonly message: string } }
  | {
      readonly type: 'salsa:bytes';
      readonly id: number;
      readonly status: number;
      readonly body: ArrayBuffer | null;
      readonly contentType: string;
    };

/** A theme's most properties, and its longest value. */
const MAX_PROPERTIES = 64;
const MAX_VALUE = 128;
const PROPERTY = /^--salsa-[a-z0-9]+(?:-[a-z0-9]+)*$/;

/** The longest name (a target's, a recording's, a session's) the frame takes. */
const MAX_NAME = 128;

const isName = (v: unknown): v is string => typeof v === 'string' && v !== '' && v.length <= MAX_NAME;
const isId = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0;

/** `data` as a host's message, or null for anything else (the frame ignores it). */
export function parseHostMessage(data: unknown): HostMessage | null {
  if (typeof data !== 'object' || data === null) return null;
  const m = data as Record<string, unknown>;
  switch (m['type']) {
    case 'salsa:open': {
      const { target, kind } = m;
      if (!isName(target) || (kind !== 'ssh' && kind !== 'vnc' && kind !== 'rdp')) return null;
      return { type: 'salsa:open', target, kind };
    }
    case 'salsa:play': {
      const { recording, kind } = m;
      if (!isName(recording) || (kind !== 'terminal' && kind !== 'desktop' && kind !== 'agent')) return null;
      return { type: 'salsa:play', recording, kind };
    }
    case 'salsa:watch': {
      const { session } = m;
      if (!isName(session)) return null;
      return { type: 'salsa:watch', session };
    }
    case 'salsa:hello':
      return { type: 'salsa:hello' };
    case 'salsa:close':
      return { type: 'salsa:close' };
    case 'salsa:theme': {
      const { properties } = m;
      if (typeof properties !== 'object' || properties === null || Array.isArray(properties)) return null;
      const entries = Object.entries(properties);
      if (entries.length > MAX_PROPERTIES) return null;
      const out: Record<string, string> = {};
      const ignored: string[] = [];
      for (const [name, value] of entries) {
        if (PROPERTY.test(name) && typeof value === 'string' && value.length <= MAX_VALUE) out[name] = value;
        else ignored.push(name);
      }
      return { type: 'salsa:theme', properties: out, ignored };
    }
    case 'salsa:ticket': {
      const { id, ticket, error } = m;
      if (!isId(id)) return null;
      if (error !== undefined && error !== null) {
        const e = error as Record<string, unknown>;
        if (typeof error !== 'object' || typeof e['code'] !== 'string') return null;
        const message = typeof e['message'] === 'string' ? e['message'] : e['code'];
        return { type: 'salsa:ticket', id, ticket: null, error: { code: e['code'], message } };
      }
      return { type: 'salsa:ticket', id, ticket, error: null };
    }
    case 'salsa:bytes': {
      const { id, status, body, contentType } = m;
      if (!isId(id) || typeof status !== 'number' || !Number.isInteger(status)) return null;
      if (body !== null && !(body instanceof ArrayBuffer)) return null;
      return { type: 'salsa:bytes', id, status, body, contentType: typeof contentType === 'string' ? contentType : 'application/octet-stream' };
    }
    default:
      return null;
  }
}

/** What the frame posts at each change of a watched session's lease (the element's `salsa-lease`
 * detail). */
export function leaseMessage(session: string, lease: { readonly state: string; readonly request: unknown }) {
  return { type: 'salsa:lease', session, state: lease.state, request: lease.request } as const;
}

/** The element a target of `kind` opens in. */
export function elementFor(kind: 'ssh' | 'vnc' | 'rdp'): SessionElement {
  return kind === 'ssh' ? 'terminal' : 'desktop';
}

/** A ticket the host handed the frame, to be used from the frame, at a `/swp/embed`: the endpoint
 * that takes embed tickets from Salsa's own pages. A ticket that names the session's node's own URL
 * (its `fallback_url` is set) connects straight to that node's `/swp/embed`, and
 * falls back to the frame's own origin's; any other connects to the frame's own origin's, whatever
 * its `url` says. The frame's own is `wss:`, or `ws:` when the frame is on plain `http:` (Salsa's
 * quick start on `http://localhost`). The page's `connect-src` names only its own origin and the
 * nodes' own URLs, so a `url` a host made up connects nowhere. Anything that isn't an object is
 * returned as it is, for the library to refuse. */
export function frameTicket(ticket: unknown, location: { readonly host: string; readonly protocol?: string }): unknown {
  if (typeof ticket !== 'object' || ticket === null) return ticket;
  const scheme = location.protocol === 'http:' ? 'ws' : 'wss';
  const own = `${scheme}://${location.host}/swp/embed`;
  const { url, fallback_url: fallback } = ticket as { url?: unknown; fallback_url?: unknown };
  const node = typeof fallback === 'string' && typeof url === 'string' ? origin(url) : null;
  if (node !== null) return { ...ticket, url: `${node}/swp/embed`, fallback_url: own };
  return { ...ticket, url: own };
}

/** `url`'s scheme and authority, or null when it isn't a URL. */
function origin(url: string): string | null {
  try {
    const { protocol, host } = new URL(url);
    return `${protocol}//${host}`;
  } catch {
    return null;
  }
}
