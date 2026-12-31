// The MCP Apps live view: an agent's desktop, live, in an MCP host's
// conversation. The host renders it for a `session_open` or `request_human` call; it asks for a
// view-only ticket bound to a key it makes (`live_view_ticket`, an app-only tool), connects to the
// edge's `/swp/live`, and shows the picture, the lease and the agent's request. Pause stops the
// agent; Take over in Salsa pauses it and opens Salsa's page, where the person takes over. It
// never controls the desktop, and keeps nothing: no cookie, no storage.

import { generatePopKey, publicJwk } from '@salsa/client/internal/net/pop.ts';
import type { CursorMessage } from '@salsa/client/internal/swp/cursor.ts';
import { MarksLayer } from '@salsa/client/internal/marks.ts';
import { leaseRequest } from '@salsa/client/internal/swp/control.ts';
import type { LeaseState } from '@salsa/client/internal/swp/control.ts';
import { Bridge, isObject } from './bridge.ts';
import type { Json } from './bridge.ts';
import { LiveConnection, liveCodecs, liveEgress, readTicket, watchUrlOf } from './connection.ts';
import type { LiveSocket, LiveTicket } from './connection.ts';
import { Picture } from './picture.ts';
import type { PictureStats } from './picture.ts';
import { View, failedCall, plainError, requestOf } from './view.ts';
import type { Part } from './view.ts';

/** The view's version, as its build defines it (vite.live-view.config.ts): the client's. */
declare const __SALSA_VERSION__: string;

function part(testid: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-testid="${testid}"]`);
  if (el === null) throw new Error(`no ${testid}`);
  return el;
}

const canvas = part('live-canvas') as unknown as HTMLCanvasElement;
const pointer = document.querySelector<SVGElement>('[data-testid="live-pointer"]')!;
// The agent's marks, over the picture as Salsa's page draws them. An
// X whose mark has gone gives the focus to the next X, else to the view's first control shown,
// else to the picture: never to the frame's body.
canvas.tabIndex = -1;
const marks = new MarksLayer(canvas.parentElement!, (next) =>
  (next ?? [...document.querySelectorAll<HTMLElement>('.buttons button')].find((b) => !b.hidden) ?? canvas).focus(),
);
new ResizeObserver(() => marks.place(canvas)).observe(canvas);
const label = document.querySelector<HTMLElement>('[data-part="request-label"]')!;
const parts = {
  root: part('live'),
  status: part('live-status'),
  request: part('live-request'),
  requestWhat: part('live-request-what'),
  requestLabel: label as Part,
  requestReason: part('live-request-reason'),
  requestNote: part('live-request-note'),
  pause: part('live-pause'),
  takeOver: part('live-take-over'),
  link: part('live-link'),
  error: part('live-error'),
  reconnect: part('live-reconnect'),
  canvas,
};
const view = new View(parts);

type Phase = 'connecting' | 'live' | 'ended' | 'error';

/** What the test hook reports. */
const state = {
  phase: 'connecting' as Phase,
  kind: null as string | null,
  egress: liveEgress(globalThis as { VideoDecoder?: unknown }),
  lease: null as { state: LeaseState; role: string } | null,
  /** Counters of the connections before this one. */
  before: { frames: 0, keyframes: 0, stills: 0, pictures: 0 },
  firstPictureMs: null as number | null,
};

/** The codecs of the gateway's video this browser decodes: each `Join` says them. */
const video = liveCodecs(globalThis as Parameters<typeof liveCodecs>[0]);

let input: Json = {};
let handle: string | null = null;
let arrived = 0;
let watchUrl: string | null = null;
/** The longest a request waits for a person: `timeout_ms`'s maximum. */
const LONGEST_REQUEST_MS = 3_600_000;
/** The latest the request shown can still be pending, by what the view was last told: epoch ms. */
let requestUntil = 0;
let requestTimer: ReturnType<typeof setTimeout> | undefined;
/** Counts the view's connections and their ends: an answer that comes for an earlier turn (a
 * second tool result, a second Reconnect, a teardown meanwhile) starts nothing. */
let turn = 0;
let connection: LiveConnection | null = null;
let picture: Picture | null = null;
/** The cursor's newest position, in desktop pixels. */
let cursor: { x: number; y: number } | null = null;

const bridge = new Bridge(window, {
  // The host's theme, where it says one: the view's colours follow it, not the browser's scheme.
  hostContext(context) {
    // By an attribute the style sheet has a rule for: the build writes `light-dark()` out for
    // browsers without it, by each rule that sets `color-scheme`, so a scheme set in a style
    // attribute would change nothing.
    if (context.theme === 'light' || context.theme === 'dark') document.documentElement.dataset.theme = context.theme;
  },
  toolInput(args) {
    input = args;
  },
  toolResult(result) {
    void begin(result);
  },
  teardown() {
    stop();
  },
});

function runId(): Json {
  return typeof input.run_id === 'string' ? { run_id: input.run_id } : {};
}

/** A tool result's summary line: its last text item. */
function lineOf(result: Json): string {
  const content = Array.isArray(result.content) ? (result.content as Json[]) : [];
  for (let i = content.length - 1; i >= 0; i--) {
    const item = content[i]!;
    if (item.type === 'text' && typeof item.text === 'string') return item.text;
  }
  return 'error: no result';
}

/** The view can't go on: the error shows alone, with Reconnect when there is a session to try
 * again, and the test hook reports it. */
function fail(text: string): void {
  state.phase = 'error';
  clearTimeout(requestTimer);
  view.failed(plainError(text), handle !== null);
}

/** Step 1: the call's result. */
async function begin(result: Json): Promise<void> {
  arrived = performance.now();
  if (result.isError === true) {
    // The agent's own call: its code, never its line, which can quote the agent's arguments.
    fail(failedCall(result));
    return;
  }
  const sc = isObject(result.structuredContent) ? result.structuredContent : {};
  if (typeof sc.handle !== 'string') {
    fail('error: the result names no session');
    return;
  }
  handle = sc.handle;
  // request_human's result: its request shows until the connection's Lease says.
  const request = requestOf(sc.request);
  if (request !== null) {
    view.setRequest(request.request);
    requestUntil = request.expires ?? Date.now() + LONGEST_REQUEST_MS;
    unfollowedRequest();
  }
  await connect();
}

/** While no `Lease` says whether the request shown is still open (before a connection's first,
 * for an ssh session's view, which has no connection, and after a connection is lost),
 * the view drops it once it can be pending no longer: at its own expiry if the tool's
 * result named one, else an hour after the view last heard of it. A person who took it meanwhile
 * has it in Salsa's page. */
function unfollowedRequest(): void {
  clearTimeout(requestTimer);
  if (view.request === null) return;
  // A second past a whole-second expiry.
  requestTimer = setTimeout(() => view.setRequest(null), Math.max(0, requestUntil - Date.now()) + 1000);
}

/** Steps 2–4: a key, a ticket through the host, then the connection. */
async function connect(): Promise<void> {
  if (handle === null) return;
  stop();
  const mine = turn;
  state.phase = 'connecting';
  view.connecting();
  let ticket: LiveTicket;
  let key: CryptoKeyPair;
  try {
    key = await generatePopKey();
    const jwk = await publicJwk(key.publicKey);
    const result = await bridge.callTool('live_view_ticket', { handle, jwk, ...runId() });
    // A later turn has the view now: this answer's ticket is left unused, and expires.
    if (mine !== turn) return;
    if (!isObject(result) || result.isError === true || !isObject(result.structuredContent)) {
      fail(isObject(result) ? lineOf(result) : 'error: no result');
      return;
    }
    const read = readTicket(result.structuredContent);
    if (read === null) {
      fail("error: the ticket's answer names no wss:// URL to connect to");
      return;
    }
    ticket = read;
  } catch (e) {
    if (mine === turn) fail(e instanceof Error ? e.message : String(e));
    return;
  }
  state.kind = ticket.kind;
  // Salsa's page for the session, or none (a service principal's): then no Pause or Take over.
  watchUrl = ticket.watch_url;
  view.setPage(watchUrl !== null);
  if (ticket.kind === 'ssh' || ticket.ticket === null || ticket.url === null || ticket.edge === null) {
    state.phase = 'live';
    view.ssh();
    return;
  }
  const current = new Picture({
    canvas,
    stills: state.egress === 'stills',
    start: arrived,
    now: () => performance.now(),
    failed(message) {
      fail(message);
      connection?.close();
    },
    drawn() {
      if (state.firstPictureMs === null) state.firstPictureMs = current.stats.first_picture_ms;
      drawPointer();
    },
  });
  picture = current;
  connection = new LiveConnection(
    {
      ticket: ticket.ticket,
      url: ticket.url,
      edge: ticket.edge,
      handle,
      egress: state.egress,
      video,
      key: key.privateKey,
      userAgent: navigator.userAgent,
      socket: (url) => new WebSocket(url) as unknown as LiveSocket,
    },
    {
      joined() {
        state.phase = 'live';
      },
      lease(m) {
        state.lease = { state: m.state, role: m.role };
        view.setLease(m.state);
        // The connection follows the request from here on.
        clearTimeout(requestTimer);
        view.setRequest(leaseRequest(m));
        requestUntil = Date.now() + LONGEST_REQUEST_MS;
        drawPointer();
      },
      marks(m) {
        marks.show(m, canvas);
      },
      video(m) {
        current.video(m);
      },
      cursor(m) {
        onCursor(m);
      },
      error(code) {
        view.error(plainError(`error code=${code}`));
      },
      ended(closed) {
        retire();
        // A failure has the view already: its line stays, alone.
        if (state.phase === 'error') return;
        state.phase = 'ended';
        // A session that has ended has no request; a lost connection leaves the one it showed,
        // noted, until it can be pending no longer.
        view.ended(closed);
        unfollowedRequest();
      },
    },
  );
}

/** Ends the connection and keeps its counts; its marks end with it. */
function retire(): void {
  marks.show(null, canvas);
  if (picture !== null) {
    const s = picture.stats;
    state.before = {
      frames: state.before.frames + s.frames,
      keyframes: state.before.keyframes + s.keyframes,
      stills: state.before.stills + s.stills,
      pictures: state.before.pictures + s.pictures,
    };
    picture.close();
    picture = null;
  }
}

function stop(): void {
  turn += 1;
  connection?.close();
  connection = null;
  retire();
}

function onCursor(m: CursorMessage): void {
  if (m.type !== 'CursorPosition') return;
  cursor = { x: m.x, y: m.y };
  drawPointer();
}

/** The arrow at the newest position, scaled with the canvas; hidden before the first and while a
 * person holds the session. */
function drawPointer(): void {
  if (cursor === null || canvas.width === 0 || state.lease?.state === 'person') {
    pointer.toggleAttribute('hidden', true);
    return;
  }
  const scale = canvas.clientWidth / canvas.width;
  pointer.style.transform = `translate(${cursor.x * scale}px, ${cursor.y * scale}px)`;
  pointer.toggleAttribute('hidden', false);
}

/** The embed's lease: the result's line on failure. */
async function lease(op: 'pause' | 'take_over'): Promise<Json | null> {
  if (handle === null) return null;
  try {
    const result = await bridge.callTool('lease', { handle, op, ...runId() });
    if (!isObject(result) || result.isError === true) {
      view.error(plainError(isObject(result) ? lineOf(result) : 'error: no result'));
      return null;
    }
    const sc = isObject(result.structuredContent) ? result.structuredContent : {};
    watchUrl = watchUrlOf(sc.watch_url) ?? watchUrl;
    // An ssh session's view has no connection to say who is in control from here on: it says
    // what it asked for, and no more.
    view.asked();
    return sc;
  } catch (e) {
    view.error(e instanceof Error ? e.message : String(e));
    return null;
  }
}

parts.pause.addEventListener('click', () => {
  void lease('pause');
});

parts.takeOver.addEventListener('click', () => {
  void (async () => {
    if ((await lease('take_over')) === null || watchUrl === null) return;
    const url = watchUrl;
    if (bridge.host?.hostCapabilities?.openLinks === undefined) {
      view.link(url);
      return;
    }
    try {
      const answer = await bridge.request('ui/open-link', { url });
      if (isObject(answer) && answer.isError === true) view.link(url);
    } catch (e) {
      if (e instanceof Error) view.link(url);
    }
  })();
});

parts.reconnect.addEventListener('click', () => {
  void connect();
});

/** The document's size, in whole CSS pixels. */
function documentSize(): { width: number; height: number } {
  const r = document.documentElement.getBoundingClientRect();
  return { width: Math.ceil(r.width), height: Math.ceil(r.height) };
}

// The host sizes the iframe to the document.
let lastSize = '';
new ResizeObserver(() => {
  const size = documentSize();
  const key = `${size.width}x${size.height}`;
  if (key === lastSize || bridge.origin === null) return;
  lastSize = key;
  bridge.notify('ui/notifications/size-changed', size);
}).observe(document.documentElement);

function stats(): Json {
  const s: PictureStats | null = picture?.stats ?? null;
  return {
    phase: state.phase,
    kind: state.kind,
    egress: state.egress,
    lease: state.lease,
    request: view.request,
    held: state.lease?.state === 'person',
    pictures: state.before.pictures + (s?.pictures ?? 0),
    frames: state.before.frames + (s?.frames ?? 0),
    keyframes: state.before.keyframes + (s?.keyframes ?? 0),
    stills: state.before.stills + (s?.stills ?? 0),
    first_picture_ms: state.firstPictureMs,
  };
}

(window as unknown as { __salsaLiveView: { stats(): Json } }).__salsaLiveView = { stats };

void bridge.initialize(__SALSA_VERSION__).then(
  () => {
    // The first size, now that the host listens.
    bridge.notify('ui/notifications/size-changed', documentSize());
  },
  () => {
    // The parent's origin can't be posted to (an opaque one, `null`): no bridge, so no view.
    fail("error: this host's frame has no origin the live view can answer");
  },
);
