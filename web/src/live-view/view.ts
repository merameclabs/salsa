// What the live view shows, every text set as text, never markup:
// the status from the newest `Lease`, the agent's request under Salsa's own sentence and the
// agent's label, Pause and Take over in Salsa while they apply, the link to open by hand, errors,
// and the end with Reconnect. The canvas is dimmed while a person holds the session.
//
// A view says who is in control only while a connection's `Lease` messages tell it. An ssh
// session's view has no connection: it keeps its own text and both buttons, says of a
// Pause only that Salsa was asked, and shows a request with a note that it can't follow it.
//
// The same holds for the request: the view shows one only while it can say something
// true of it. A session that has ended has none, and a failure shows its line alone. A view whose
// connection is lost keeps the request it showed, with a note that it can't follow it.

import { AGENT_WORDS_LABEL, KIND_TEXT, requestSentence } from './request-text.ts';
import type { LeaseRequest, LeaseState } from '@salsa/client/internal/swp/control.ts';

/** What a part of the page needs: its text and whether it shows. */
export interface Part {
  textContent: string | null;
  hidden: boolean | string;
}

/** The canvas's part: dimmed while held. */
export interface CanvasPart {
  style: { opacity: string };
}

/** What the view shows, by name, for its look: the status's dot takes its colour from it. */
export type ViewState = 'connecting' | LeaseState | 'ssh' | 'ended' | 'error';

/** The view's root: its state by name (`data-state`). */
export interface RootPart {
  dataset: { state?: string };
}

export interface ViewParts {
  root: RootPart;
  status: Part;
  request: Part;
  requestWhat: Part;
  requestLabel: Part;
  requestReason: Part;
  requestNote: Part;
  pause: Part;
  takeOver: Part;
  link: Part;
  error: Part;
  reconnect: Part;
  canvas: CanvasPart;
}

export { AGENT_WORDS_LABEL, KIND_TEXT, requestSentence };

export const STATUS: Record<LeaseState, string> = {
  agent: 'The agent is working.',
  paused: 'Paused: no one is in control.',
  person: "A person is in control. The agent’s view is hidden until they hand back.",
};

export const CONNECTING = 'Connecting…';
export const SSH_TEXT = 'An SSH session has no desktop to show.';
/** An ssh session's status after its Pause or Take over: what the view did, not who is in control. */
export const SSH_ASKED_TEXT = `${SSH_TEXT} Salsa was asked to pause the agent: its page shows who is in control now.`;
/** Under a request the view has no connection to follow. */
export const UNFOLLOWED_NOTE = "This view can’t show an SSH session: Salsa’s page shows whether the request is still open.";
/** Where Pause and Take over would be, for a session Salsa's page doesn't show (a service
 * principal's): only that page ends a pause, so the view starts none. */
export const NO_PAGE_NOTE =
  "Pause and Take over aren’t offered here: Salsa’s page doesn’t show this agent’s sessions, so no one could hand the session back.";
/** Under an ssh session's request when no page shows the session either. */
export const UNFOLLOWED_NO_PAGE_NOTE =
  "This view can’t show an SSH session: the request is open until its time runs out.";
export const ENDED_TEXT = 'This session ended.';
export const DISCONNECTED_TEXT = 'Disconnected.';
/** Under a request whose view lost its connection. */
export const DISCONNECTED_NOTE = "This view has lost its connection: Salsa’s page shows whether the request is still open.";
/** The same, for a session no page shows. */
export const DISCONNECTED_NO_PAGE_NOTE = "This view has lost its connection: it can’t tell whether the request is still open.";
/** A failed call of the agent's, by its code alone (`failedCall`). */
export const CALL_FAILED = 'That didn’t work';

/** What the view says of a tool call of the agent's that failed: Salsa's code for it, and no
 * more. The result's own line can quote the agent's arguments at any length (`kind is "…"`), and
 * here it would read as Salsa's words, outside the label the agent's reason shows under. */
export function failedCall(result: Record<string, unknown>): string {
  const sc = result.structuredContent;
  const named = typeof sc === 'object' && sc !== null ? (sc as Record<string, unknown>).code : undefined;
  let code = typeof named === 'string' ? named : null;
  if (code === null && Array.isArray(result.content)) {
    for (const item of result.content as Record<string, unknown>[]) {
      const text = typeof item?.text === 'string' ? item.text : '';
      code = /^error code=([a-z0-9_]+)/.exec(text)?.[1] ?? code;
    }
  }
  if (code === null || !/^[a-z0-9_]{1,64}$/.test(code)) return `${CALL_FAILED}.`;
  return Object.hasOwn(WHY, code) ? `${CALL_FAILED}: ${WHY[code]} (${code}).` : `${CALL_FAILED} (${code}).`;
}

/** Why Salsa refused, for the codes a person meets here, in plain words (no capital, no stop). */
const WHY: Readonly<Record<string, string>> = {
  session_expired: 'the session is over',
  control_revoked: 'a person has taken over',
  paused: 'the agent is paused',
  rate_limited: 'Salsa is busy. Try again shortly',
  at_capacity: 'Salsa is busy. Try again shortly',
  forbidden: 'this agent may not do that',
  unauthenticated: 'the agent’s sign-in has ended',
};
/** A refusal with no words of its own. */
export const REFUSED = 'Salsa couldn’t do that';
/** The view never began: its own trouble (`error: …`), after this. */
export const NOT_STARTED = 'The live view couldn’t start';

/** A line of Salsa's (`error code=CODE …: MESSAGE`) in plain words, with its code after them for
 * whoever is asked about it: `The session is over (session_expired).` The message after the code
 * isn't shown: it can quote a call's arguments. The view's own trouble (`error: WHAT`) reads
 * `The live view couldn’t start: WHAT.` Any other text is as it came. */
export function plainError(line: string): string {
  const code = /^error code=([a-z0-9_]{1,64})(?![a-z0-9_])/.exec(line)?.[1];
  if (code !== undefined) {
    const why = Object.hasOwn(WHY, code) ? WHY[code]! : REFUSED;
    return `${why[0]!.toUpperCase()}${why.slice(1)} (${code}).`;
  }
  const own = /^error: (.+)$/s.exec(line)?.[1];
  return own !== undefined ? `${NOT_STARTED}: ${own}.` : line;
}

/** The agent's open request in a tool's result (`request_human`'s `structuredContent.request`),
 * and when it runs out (epoch ms), if it says. Null unless it has a kind and a reason. */
export function requestOf(value: unknown): { request: LeaseRequest; expires: number | null } | null {
  if (typeof value !== 'object' || value === null) return null;
  const r = value as Record<string, unknown>;
  if (typeof r.kind !== 'string' || typeof r.reason !== 'string') return null;
  // A kind this view doesn't know reads as `other`'s sentence (`requestSentence`).
  const request = { kind: r.kind as LeaseRequest['kind'], reason: r.reason };
  const expires = typeof r.expires_at === 'string' ? Date.parse(r.expires_at) : NaN;
  return { request, expires: Number.isNaN(expires) ? null : expires };
}

export function openByHand(url: string): string {
  return `Open ${url} in your browser to take over.`;
}

export class View {
  readonly #p: ViewParts;
  #lease: LeaseState | null = null;
  /** No desktop (an ssh session): the status stays the ssh text, and both buttons stay. */
  #ssh = false;
  /** Ended or failed: no status of the lease, and no Pause or Take over. */
  #over = false;
  /** Salsa's page shows the session: without one, no Pause and no Take over. */
  #page = true;
  /** The request shown, if any. */
  #request: LeaseRequest | null = null;

  constructor(parts: ViewParts) {
    this.#p = parts;
    parts.requestLabel.textContent = AGENT_WORDS_LABEL;
    parts.requestNote.textContent = UNFOLLOWED_NOTE;
    parts.requestNote.hidden = true;
    this.connecting();
  }

  /** The request shown, or none. */
  get request(): LeaseRequest | null {
    return this.#request;
  }

  /** Before a `Lease`: `Connecting…`, no buttons. */
  connecting(): void {
    this.#over = false;
    this.#lease = null;
    this.#p.reconnect.hidden = true;
    this.#p.error.hidden = true;
    this.#p.status.textContent = this.#ssh ? SSH_TEXT : CONNECTING;
    this.#p.status.hidden = false;
    this.#state(this.#ssh ? 'ssh' : 'connecting');
    this.#buttons();
    this.#dim(false);
  }

  /** An ssh session: no picture, and no connection to say who is in control. Pause and Take
   * over in Salsa stay: each changes nothing unless the agent holds the session. */
  ssh(): void {
    this.#ssh = true;
    this.#lease = null;
    this.#p.status.textContent = SSH_TEXT;
    this.#state('ssh');
    this.#buttons();
    // A request from the tool's result: nothing will follow it.
    if (this.#request !== null) this.setRequest(this.#request, false);
  }

  /** Whether Salsa's page shows the session (`live_view_ticket` names a `watch_url`). Without
   * one, nobody could end a pause or take over: the buttons go, and a line says why. */
  setPage(shown: boolean): void {
    this.#page = shown;
    this.#p.requestNote.textContent = this.#note();
    if (!shown) {
      this.#p.link.textContent = NO_PAGE_NOTE;
      this.#p.link.hidden = false;
    } else if (this.#p.link.textContent === NO_PAGE_NOTE) {
      this.#p.link.hidden = true;
    }
    this.#buttons();
  }

  /** An ssh session's Pause or Take over was answered: the view says what it asked for. Who is
   * in control from then on it can't know. */
  asked(): void {
    if (this.#ssh && !this.#over) this.#p.status.textContent = SSH_ASKED_TEXT;
  }

  /** The newest `Lease`'s state, from the connection. */
  setLease(state: LeaseState): void {
    if (this.#ssh) return;
    this.#lease = state;
    if (!this.#over) {
      this.#p.status.textContent = STATUS[state];
      this.#state(state);
    }
    this.#buttons();
    this.#dim(state === 'person');
  }

  /** The agent's open request, or none. Its reason is text, under the agent's label. A request
   * that no connection `follows` (an ssh session's, from the tool's result; one a lost connection
   * left) says so. */
  setRequest(request: LeaseRequest | null, follows = true): void {
    this.#request = request;
    if (request === null) {
      this.#p.request.hidden = true;
      this.#p.requestWhat.textContent = '';
      this.#p.requestReason.textContent = '';
      this.#p.requestNote.hidden = true;
      return;
    }
    this.#p.requestWhat.textContent = requestSentence(request.kind);
    this.#p.requestReason.textContent = request.reason;
    this.#p.requestNote.textContent = this.#note();
    this.#p.requestNote.hidden = follows;
    this.#p.request.hidden = false;
  }

  /** Why the view can't follow the request it shows, and where to look instead. */
  #note(): string {
    if (this.#ssh) return this.#page ? UNFOLLOWED_NOTE : UNFOLLOWED_NO_PAGE_NOTE;
    return this.#page ? DISCONNECTED_NOTE : DISCONNECTED_NO_PAGE_NOTE;
  }

  /** The view can't go on (a failed call, a picture that doesn't decode): the line alone, with
   * no status and no request beside it (the view can say nothing of either now), and Reconnect
   * when there is a session to `retry`. */
  failed(text: string, retry: boolean): void {
    this.#over = true;
    this.setRequest(null);
    this.#p.status.textContent = '';
    this.#p.status.hidden = true;
    this.#p.reconnect.hidden = !retry;
    this.#state('error');
    this.#buttons();
    this.#dim(false);
    this.error(text);
  }

  /** A failed call or an end: its line, as text. */
  error(text: string): void {
    this.#p.error.textContent = text;
    this.#p.error.hidden = false;
  }

  /** Take over without a link the host opens: the URL to open by hand. */
  link(url: string): void {
    this.#p.link.textContent = openByHand(url);
    this.#p.link.hidden = false;
  }

  /** The session ended (`closed`), or the connection did: the text, and Reconnect. A session
   * that has ended has no request: it closed with the session. A lost connection leaves the
   * request it showed, which may still be open, with the note that the view can't follow it. */
  ended(closed: boolean): void {
    this.#over = true;
    if (closed) this.setRequest(null);
    else if (this.#request !== null) this.setRequest(this.#request, false);
    this.#p.status.textContent = closed ? ENDED_TEXT : DISCONNECTED_TEXT;
    this.#p.status.hidden = false;
    this.#p.reconnect.hidden = false;
    this.#state('ended');
    this.#buttons();
    this.#dim(false);
  }

  /** Pause while the agent works; Take over in Salsa while it works or is paused. An ssh
   * session's view doesn't know which: it offers both. Neither for a session no page shows. */
  #buttons(): void {
    const s = this.#lease;
    const live = !this.#over && this.#page;
    this.#p.pause.hidden = !(live && (s === 'agent' || this.#ssh));
    this.#p.takeOver.hidden = !(live && (s === 'agent' || s === 'paused' || this.#ssh));
  }

  #state(state: ViewState): void {
    this.#p.root.dataset.state = state;
  }

  #dim(held: boolean): void {
    this.#p.canvas.style.opacity = held ? '0.35' : '1';
  }
}
