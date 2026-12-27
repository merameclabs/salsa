// A session's link to its net worker: the worker, its messages in order
// (delivery.ts), and the host's ticket source, which the worker asks through this thread because
// a worker can't call the page's functions. Each session object has its own link; Salsa's page
// shares one between its terminal and its desktop (through the internal entry), as its one
// session is either and a join learns which only once it is attached.
//
// An animation frame drains the worker's ring (a cross-origin isolated page's), then runs the
// sessions' frame work, so that an echo is painted in the first frame after it arrives. Frames
// are asked for, not kept running: a callback every frame makes the browser begin a frame sixty
// times a second with nothing to draw. A session asks with `wake` when it has something to draw.

import { Inbox } from './net/delivery.ts';
import type { FromWorker, Posted, ToWorker } from './net/protocol.ts';
import { Ring } from './net/ring.ts';
import { publicJwk } from './net/pop.ts';
import { type DialAhead, LAUNCH_AHEAD_MS, type PublicJwk, TicketError, type TicketRequest, type TicketSource } from './net/tickets.ts';
import type { TransportMode } from './net/transport.ts';
import { sessionWorker } from './workers.ts';

export type LinkListener = (message: FromWorker) => void;

/** What the net worker takes before `init` (net/worker.ts): the rest needs its connection. */
const BEFORE_INIT: ReadonlySet<ToWorker['type']> = new Set(['init', 'ticket', 'displayPort', 'visibility', 'audioPort', 'audioLatency']);

export class Link {
  readonly #worker: Worker;
  readonly #ring: SharedArrayBuffer | undefined;
  readonly #inbox: Inbox;
  readonly #tickets: TicketSource;
  readonly #listeners: LinkListener[] = [];
  readonly #frames: ((now: number) => void)[] = [];
  /** The worker's ticket requests in flight, by id. */
  readonly #requests = new Map<number, AbortController>();
  /** An open's ticket asked of the host before the worker asked for it (`launchAhead`), until
   * the worker's request takes it, or `LAUNCH_AHEAD_MS`. */
  #early: { target: string; jwk: PublicJwk; answer: Promise<unknown>; abort: AbortController; timer: ReturnType<typeof setTimeout> } | null = null;
  /** The newest `launchAhead`: an older one whose key is still being read asks nothing. */
  #aheads = 0;
  /** An animation frame is asked for. */
  #framing = false;
  #frame = 0;
  #inited = false;
  /** What was posted before `init` that the worker would drop without a connection: posted, in
   * order, right after `init`. A join's or an open's own promises may settle before the session's
   * key pair is made (Firefox's join was dropped so, and never connected). */
  readonly #beforeInit: [ToWorker, Transferable[]][] = [];
  /** The worker was ended: nothing more is posted or delivered. */
  #ended = false;
  /** The frame loop was stopped too (`dispose`). */
  #stopped = false;
  /** The worker has posted something: it loaded. */
  #heard = false;
  /** @internal Called when the worker fails before it posted anything: its script didn't load
   * (not at the URL, or refused by the page's CSP). */
  onloaderror: (() => void) | null = null;

  /** `url` is the net worker's script URL, already through the Trusted Types policy. */
  constructor(url: string | URL, tickets: TicketSource, name = 'salsa-net') {
    this.#tickets = tickets;
    // One `prepareSessions()` started ahead, if one is ready (workers.ts).
    this.#worker = sessionWorker(url, name);
    // The worker's ring, when the page is cross-origin isolated (Salsa's own page is: the edge
    // sends COOP and COEP). Without it, messages are posted.
    this.#ring = globalThis.crossOriginIsolated === true ? Ring.buffer() : undefined;
    this.#inbox = new Inbox(this.#ring, (m) => this.#apply(m));
    this.#worker.addEventListener('message', (e: MessageEvent<Posted>) => {
      this.#heard = true;
      this.#inbox.posted(e.data);
    });
    this.#worker.addEventListener('error', (e) => {
      if (!this.#heard && !this.#ended) this.onloaderror?.();
      this.#emit({ type: 'state', state: { status: 'error', version: null, transport: null, path: null, detail: `net worker failed: ${e.message}` } });
    });
  }

  /** Whether `init` was posted. */
  get inited(): boolean {
    return this.#inited;
  }

  /** Sets the worker up with the session's key pair, its transport choice, and where it dials ahead
   * (the ticket source's `dialAhead`). */
  init(keys: CryptoKeyPair, transport: TransportMode): void {
    if (this.#inited || this.#ended) return;
    this.#inited = true;
    this.post({ type: 'init', keys, transport, dialAhead: (this.#tickets as { dialAhead?: string | DialAhead | null }).dialAhead, ...(this.#ring === undefined ? {} : { ring: this.#ring }) });
    for (const [message, transfer] of this.#beforeInit.splice(0)) this.post(message, transfer);
  }

  post(message: ToWorker, transfer: Transferable[] = []): void {
    if (this.#ended) return;
    if (!this.#inited && !BEFORE_INIT.has(message.type)) {
      this.#beforeInit.push([message, transfer]);
      return;
    }
    this.#worker.postMessage(message, { transfer });
  }

  /**
   * An open of `target` follows (a session's `open()`), by the session whose key pair is `keys`:
   * the worker is told, which dials ahead and asks for the ticket (`SwpConnection.launchAhead`),
   * and the host's ticket source is asked here and now, not when the worker's request reaches
   * this thread. At a click this thread is busy making the session's view for tens of
   * milliseconds, and the worker's request waited behind that: the ticket's own request then
   * left some 15 ms after the click's work began where it now leaves within it, and its answer
   * is here when the thread is next free. The worker's request for the same open takes that
   * answer; anything else it asks for first, a `close`, or `LAUNCH_AHEAD_MS` gives it up.
   * With the key's public `jwk` at hand (a key made ahead: workers.ts), the source is asked
   * before this returns; without it, once WebCrypto has read it, which is a task of its own.
   */
  launchAhead(target: string, keys: CryptoKeyPair, jwk?: PublicJwk): void {
    this.post({ type: 'launchAhead', target });
    const ahead = ++this.#aheads;
    const ask = (jwk: PublicJwk): void => {
      if (this.#ended || ahead !== this.#aheads) return;
      this.#dropEarly();
      const abort = new AbortController();
      const early = { target, jwk, answer: this.#answer({ kind: 'open', target, jwk }, abort.signal), abort, timer: setTimeout(() => this.#dropEarly(early), LAUNCH_AHEAD_MS) };
      // Its failure is the request's to hear, when it takes it.
      early.answer.catch(() => {});
      this.#early = early;
    };
    if (jwk !== undefined) ask(jwk);
    // No key to show: the worker's own request says so.
    else void publicJwk(keys.publicKey).then(ask, () => {});
  }

  /** Gives up the ticket asked ahead (`early`, or whichever there is). */
  #dropEarly(early = this.#early): void {
    if (early === null || this.#early !== early) return;
    this.#early = null;
    clearTimeout(early.timer);
    early.abort.abort();
  }

  /** Adds a listener for the worker's messages, in order; listeners run in the order added. */
  listen(listener: LinkListener): void {
    this.#listeners.push(listener);
  }

  /** Adds work for each animation frame the link runs (`wake`), after the ring is drained. */
  onFrame(work: (now: number) => void): void {
    this.#frames.push(work);
  }

  /** Asks for the next animation frame: one, however often it is asked for before it comes. */
  wake(): void {
    if (this.#stopped || this.#framing) return;
    this.#framing = true;
    this.#frame = requestAnimationFrame(() => this.#onFrame());
  }

  /** Ends the worker: nothing more is posted or delivered. The frame work goes on (Salsa's page
   * ends its link in a view that connects nowhere, and its terminal is still drawn from frames). */
  terminate(): void {
    if (this.#ended) return;
    this.#ended = true;
    this.#dropEarly();
    for (const abort of this.#requests.values()) abort.abort();
    this.#requests.clear();
    this.#worker.terminate();
  }

  /** Ends the worker and the frame loop. */
  dispose(): void {
    this.terminate();
    this.#stopped = true;
    if (this.#framing) cancelAnimationFrame(this.#frame);
  }

  get terminated(): boolean {
    return this.#ended;
  }

  #onFrame(): void {
    this.#framing = false;
    if (this.#stopped) return;
    // First, so a diff it applies is painted in this frame: the terminal renders in its frame work.
    this.#inbox.drain();
    const now = performance.now();
    for (const work of this.#frames) work(now);
  }

  #apply(message: FromWorker): void {
    if (this.#ended) return;
    switch (message.type) {
      case 'ticketRequest':
        this.#ask(message.id, message.request);
        return;
      case 'ticketAbort':
        this.#requests.get(message.id)?.abort();
        this.#requests.delete(message.id);
        return;
    }
    this.#emit(message);
  }

  #emit(message: FromWorker): void {
    for (const listener of this.#listeners) listener(message);
  }

  /** The host's ticket source's answer to `request`. A source that throws synchronously fails
   * like one that rejects. */
  #answer(request: TicketRequest, signal: AbortSignal): Promise<unknown> {
    try {
      return Promise.resolve(this.#tickets(request, signal));
    } catch (e) {
      return Promise.reject(e);
    }
  }

  /** Asks the host's ticket source for the worker, and posts back its answer, unless the worker
   * withdrew the request meanwhile. The open that was asked for ahead (`launchAhead`) takes that
   * answer; any other request gives it up. */
  #ask(id: number, request: TicketRequest): void {
    const early = this.#early;
    let abort: AbortController;
    let answer: Promise<unknown>;
    if (early !== null && request.kind === 'open' && request.target === early.target && request.jwk.x === early.jwk.x && request.jwk.y === early.jwk.y) {
      this.#early = null;
      clearTimeout(early.timer);
      ({ abort, answer } = early);
    } else {
      this.#dropEarly();
      abort = new AbortController();
      answer = this.#answer(request, abort.signal);
    }
    this.#requests.set(id, abort);
    answer.then(
      (ticket) => {
        if (this.#requests.delete(id)) this.post({ type: 'ticket', id, ticket, error: null });
      },
      (e: unknown) => {
        if (!this.#requests.delete(id)) return;
        const code = e instanceof TicketError || (e instanceof Error && e.name === 'TicketError' && typeof (e as TicketError).code === 'string')
          ? (e as TicketError).code
          : null;
        this.post({ type: 'ticket', id, ticket: null, error: { code, message: e instanceof Error ? e.message : String(e) } });
      },
    );
  }
}
