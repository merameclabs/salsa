// The iframe page, served at /embed/frame (and at /guacamole/, where
// guacamole.ts drives it instead): one of Salsa's elements,
// filling the frame, which the host page drives by postMessage (protocol.ts says what each message
// is): a target opened, a recording played, or the desktop of the host's run watched. The page has
// no credential and calls no API: each ticket comes from the host (which asks its backend, which
// asks Salsa's `POST /api/v1/embed/tickets`), and so do a recording's bytes. It
// connects to its own origin's /swp/embed, which takes only embed tickets, or straight to the
// session's node's own (frameTicket).

import { type RecordingSource, type Ticket, TicketError, type TicketRequest } from '@salsa/client';
import { PROPERTIES, type SalsaDesktopElement, type SalsaPlayerElement, type SalsaTerminalElement } from '@salsa/elements';

import './frame.css';
import { whyFramed } from './messages/en.ts';
import { lineFor, noticeElement } from './notice.ts';
import { type FrameElement, type HostMessage, closedStatus, elementFor, frameTicket, leaseMessage, parseHostMessage } from './protocol.ts';

type Shown = SalsaTerminalElement | SalsaDesktopElement | SalsaPlayerElement;

/** The origin of the page that framed this one, from its first message; null before it. */
let host: string | null = null;
/** What the frame shows: the element, which kind it is, its session (or recording) for the
 * closing report, the session it watches (null unless a `salsa:watch` showed it), and what stops
 * its listeners. */
let shown: {
  readonly element: Shown;
  readonly which: FrameElement;
  readonly session: () => string | null;
  readonly watching: string | null;
  readonly listening: AbortController;
} | null = null;
let nextId = 0;
const waiting = new Map<number, (message: HostMessage) => void>();

function post(message: object): void {
  if (host !== null) window.parent.postMessage(message, host);
}

/** Asks the host, and waits for its answer to this request (or the abort). */
function ask(message: object, signal: AbortSignal): Promise<HostMessage> {
  const id = nextId++;
  return new Promise((resolve, reject) => {
    const abort = () => {
      waiting.delete(id);
      reject(signal.reason);
    };
    if (signal.aborted) return abort();
    signal.addEventListener('abort', abort, { once: true });
    waiting.set(id, (answer) => {
      signal.removeEventListener('abort', abort);
      resolve(answer);
    });
    post({ ...message, id });
  });
}

const tickets = async (request: TicketRequest, signal: AbortSignal): Promise<Ticket> => {
  const answer = await ask({ type: 'salsa:ticket-request', request }, signal);
  if (answer.type !== 'salsa:ticket') throw new TicketError('ticket_source');
  if (answer.error !== null) throw new TicketError(answer.error.code, answer.error.message);
  return frameTicket(answer.ticket, location) as Ticket;
};

const source: RecordingSource = async (request, signal) => {
  const fromMs = request.format === 'records' ? request.fromMs : 0;
  const answer = await ask({ type: 'salsa:bytes-request', recording: request.recording, format: request.format, fromMs }, signal);
  if (answer.type !== 'salsa:bytes' || answer.status !== 200 || answer.body === null) {
    throw new Error(`the recording's bytes answered ${answer.type === 'salsa:bytes' ? answer.status : 'nothing'}`);
  }
  return new Response(answer.body, { headers: { 'Content-Type': answer.contentType } });
};

/** The frame's line over the session it shows, or none. */
let notice: HTMLElement | null = null;

/** The frame's line for a session element's state: `Connecting…` until it opens, nothing while it
 * is open, and its end or why it never opened after that, with `again` (which opens it anew) as
 * its one action, if any. The host hears each state too (`reportStatus`). */
function sayStatus(element: SalsaTerminalElement | SalsaDesktopElement, signal: AbortSignal, again: (() => void) | null): void {
  let opened = false;
  const say = () => {
    const { status, error } = element.status;
    if (status === 'open') opened = true;
    const line = lineFor(status, error, opened, again !== null, whyFramed);
    notice?.remove();
    notice = line === null ? null : noticeElement(line, () => again?.());
    if (notice !== null) document.body.append(notice);
  };
  element.addEventListener('salsa-status', say, { signal });
  say();
}

/** Closes what the frame shows, if anything, and tells the host: removing an element closes its
 * session (or disposes its player) without an event of its own, so the frame reports the close. */
function clear(): void {
  notice?.remove();
  notice = null;
  if (shown === null) return;
  const { element, which, session, listening } = shown;
  shown = null;
  listening.abort();
  const closed = closedStatus(which, session());
  element.remove();
  post(closed);
}

/** Shows `element` in place of what the frame showed, which is closed and reported closed first.
 * The listeners take `signal`, so that the replaced element's late events say nothing. */
function show<E extends Shown>(
  element: E,
  which: FrameElement,
  session: () => string | null,
  watching: string | null = null,
): { element: E; signal: AbortSignal } {
  clear();
  const listening = new AbortController();
  shown = { element, which, session, watching, listening };
  element.assets = __SALSA_CLIENT_ASSETS__;
  document.body.append(element);
  return { element, signal: listening.signal };
}

/** Posts the session element's state to the host at each change, until `signal` aborts. */
function reportStatus(element: SalsaTerminalElement | SalsaDesktopElement, which: FrameElement, signal: AbortSignal): void {
  const report = () => {
    const { status, session, error, path } = element.status;
    post({ type: 'salsa:status', element: which, status, session, error, path });
  };
  element.addEventListener('salsa-status', report, { signal });
}

function open(target: string, kind: 'ssh' | 'vnc' | 'rdp'): void {
  const which = elementFor(kind);
  const made: SalsaTerminalElement | SalsaDesktopElement = document.createElement(which === 'terminal' ? 'salsa-terminal' : 'salsa-desktop');
  const { element, signal } = show(made, which, () => made.status.session);
  if (kind === 'rdp') (element as SalsaDesktopElement).protocol = 'rdp';
  reportStatus(element, which, signal);
  sayStatus(element, signal, () => open(target, kind));
  element.target = target;
  element.tickets = tickets;
  element.connect();
  element.focus();
}

/** Watches `session`, the desktop of a run the host's backend started: a desktop that joins it as
 * a live view, whose lease the frame passes on. A watch of the session the frame already watches
 * goes on as it is, unless it has ended. */
function watch(session: string): void {
  if (shown !== null && shown.watching === session && !['closed', 'error'].includes((shown.element as SalsaDesktopElement).status.status)) return;
  const made = document.createElement('salsa-desktop');
  const { element, signal } = show(made, 'desktop', () => made.status.session ?? session, session);
  reportStatus(element, 'desktop', signal);
  // A watched desktop ends with its run: there is nothing to open again.
  sayStatus(element, signal, null);
  element.addEventListener('salsa-lease', (e) => post(leaseMessage(session, e.detail)), { signal });
  element.tickets = tickets;
  element.join(session);
}

function play(recording: string, kind: 'terminal' | 'desktop' | 'agent'): void {
  const { element: player, signal } = show(document.createElement('salsa-player'), 'player', () => recording);
  const report = () => {
    if (!signal.aborted) post({ type: 'salsa:status', element: 'player', status: player.state, session: recording, error: player.error?.code ?? null, path: null });
  };
  player.addEventListener('salsa-player-state', report, { signal });
  player.source = source;
  player.recording = recording;
  player.kind = kind;
  player
    .load()
    .then(() => player.play())
    .catch(report);
}

/** Every custom property an element reads: the only ones a host's theme sets here. */
const THEMED: ReadonlySet<string> = new Set([PROPERTIES.background, PROPERTIES.agentMark, PROPERTIES.terminalPadding, ...Object.values(PROPERTIES.terminal)]);
/** The properties the host's last theme set. */
let themed: string[] = [];

/** The host's theme in place of its last one: each property the elements read, on the page, which
 * every element inherits, and the shown terminal or player redrawn in it. Others are ignored, each
 * named in a warning, as are `ignored`, the entries the message's parse left out. */
function theme(properties: Readonly<Record<string, string>>, ignored: readonly string[]): void {
  const style = document.documentElement.style;
  for (const name of themed) style.removeProperty(name);
  themed = Object.keys(properties).filter((name) => THEMED.has(name));
  for (const name of themed) style.setProperty(name, properties[name]!);
  // A terminal or a recording already shown takes it at once.
  const element = shown?.element;
  if (element !== undefined && 'refreshTheme' in element) element.refreshTheme();
  const unknown = [...ignored, ...Object.keys(properties).filter((name) => !THEMED.has(name))];
  if (unknown.length > 0) {
    console.warn(`Salsa: salsa:theme ignored ${unknown.map((name) => JSON.stringify(name)).join(', ')}: not a property the embedder's guide lists, or a value that isn't a short string`);
  }
}

/** The host's message, handled. */
function receive(event: MessageEvent): void {
  // Only the page that framed this one, which frame-ancestors made one of [embed] origins.
  if (event.source !== window.parent || window.parent === window) return;
  const message = parseHostMessage(event.data);
  if (message === null) return;
  host = event.origin;
  switch (message.type) {
    case 'salsa:hello':
      // A host that began to listen after this page's first `salsa:ready` learns it listens.
      post({ type: 'salsa:ready' });
      break;
    case 'salsa:open':
      open(message.target, message.kind);
      break;
    case 'salsa:play':
      play(message.recording, message.kind);
      break;
    case 'salsa:watch':
      watch(message.session);
      break;
    case 'salsa:close':
      clear();
      break;
    case 'salsa:theme':
      theme(message.properties, message.ignored);
      break;
    case 'salsa:ticket':
    case 'salsa:bytes': {
      const answer = waiting.get(message.id);
      waiting.delete(message.id);
      answer?.(message);
      break;
    }
  }
}

if (location.pathname.startsWith('/guacamole/')) {
  // Guacamole's addresses: the page's address drives it, not a
  // host's messages.
  void import('./guacamole.ts').then((page) => page.guacamole());
} else {
  window.addEventListener('message', receive);
  // It says nothing but that it listens, so any origin may hear it. A host that listens only
  // later asks with `salsa:hello`, which is answered above.
  if (window.parent !== window) window.parent.postMessage({ type: 'salsa:ready' }, '*');
}
