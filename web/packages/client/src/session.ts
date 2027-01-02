// What a terminal and a desktop session share: the host's ticket source,
// the net worker's link, the status and its events, and the calls that open, join, close and
// answer. `TerminalSession` and `DesktopSession` add their screens.
//
// - **Status.** `idle` until the first `open` or `join`; then the worker's session state
//   (`connecting`, `prompt`, `open`, `closed`, `error`), `reconnecting` while an open session's
//   connection is resumed, and `error` for a failure before the worker could start
//   (`trusted_types`, or `assets_failed` when a worker or a WebAssembly module doesn't load). A
//   `status` event fires on every change of the detail, an `error` event whenever its error
//   becomes non-null.
// - **Close** reads `closed` at once, in every state: an open still making its screen posts
//   nothing, and the worker gives up a launch the server hasn't seen (connection.ts).

import { type AssetUrls, assetUrls } from './assets.ts';
import { DEFAULT_CHORD, DEFAULT_ESCAPE_CHORD, type EscapeChord, parseEscapeChord } from './escape.ts';
import type { FileMoves, FilesNotice, FileWay } from './file-transfers.ts';
import { FullScreen } from './fullscreen.ts';
import { Link } from './link.ts';
import { type FromWorker, type NetState, type PromptState, type Proxmox, type Redirect, type SessionState, sessionBusy } from './net/protocol.ts';
import { generatePopKey } from './net/pop.ts';
import type { TicketSource } from './net/tickets.ts';
import { type TransportMode, transportMode } from './net/transport.ts';
import type { FilesMessage } from './swp/index.ts';
import { type MadeKey, pictureShown, sessionKey } from './workers.ts';
import { scriptUrl } from './trusted-types.ts';
import { type WatchersDetail, watchersDetail } from './watchers.ts';

/** How a session connects: WebTransport where it works, else WSS (`auto`), or one of them. */
export type Transport = 'auto' | 'webtransport' | 'wss';

export interface SessionOptions {
  /** Asked for a ticket for each attachment: an open, a join, and each resume after a drop. */
  readonly tickets: TicketSource;
  /** Where the package's `dist/` files are served, on the page's own origin; by default the
   * directory of `salsa-client.js`. */
  readonly assets?: string | URL;
  /** Default `auto`: WebTransport where it works, else WSS. */
  readonly transport?: Transport;
}

export type SessionStatus = 'idle' | 'connecting' | 'prompt' | 'open' | 'reconnecting' | 'closed' | 'error';

export interface StatusDetail {
  readonly status: SessionStatus;
  /** The session's id, once opened or joined. */
  readonly session: string | null;
  /** The id of the session's recording, where its skipped lines are read: the session's own, or
   * for a tty job joined by `HANDLE/JOB`, its watch session's. */
  readonly recording: string | null;
  /** This attachment's slot. */
  readonly viewer: string | null;
  readonly role: 'controller' | 'viewer' | null;
  readonly transport: 'webtransport' | 'wss' | null;
  /** Where its connection went, for a ticket that named the session's node's own
   * URL: `direct` there, or `fallback` to the instance's URL, carried to the node by another
   * (the node's didn't answer). Null for any other ticket. */
  readonly path: 'direct' | 'fallback' | null;
  /** Why it ended or failed: an `Open` or `Join` refused (`unknown_target`, …), a `Closed` reason
   * (`adapter_failed`, …), `ticket_refused`, a `TicketError`'s code, `ticket_source`,
   * `ticket_invalid`, `trusted_types`, `assets_failed` or `wrong_kind`. */
  readonly error: string | null;
  /** A terminal's shell exited with this status (`3` after `exit 3`); null otherwise. */
  readonly exitStatus: number | null;
  /** A terminal's shell was killed by this signal, as the target names it (`TERM`, `KILL`); null
   * otherwise. */
  readonly exitSignal: string | null;
}
export interface ReadyDetail {
  readonly session: string;
}
export interface ErrorDetail {
  readonly code: string;
  readonly message: string;
  /** A `certificate_mismatch`'s certificate the target presented, when the server said: its
   * SHA-256, in lowercase hex (`SessionState.presented`; the message ends with it too). */
  readonly presented?: string;
  /** Why a `target_unsupported`'s target is, when the server said: `legacy` or `drawing`
   * (`SessionState.unsupported`; the message ends with it in words). */
  readonly unsupported?: 'legacy' | 'drawing';
  /** Why a `target_unreachable`'s target is, when the server said: `waiting` or `offline`
   * (`SessionState.unreachable`; the message ends with it in words). */
  readonly unreachable?: 'waiting' | 'offline';
  /** Why an RDS broker's redirect wasn't followed, when the server said (`SessionState.redirect`). */
  readonly redirect?: Redirect;
  /** Why a Proxmox console didn't open, when the server said (`SessionState.proxmox`). */
  readonly proxmox?: Proxmox;
}
export interface ClipboardDetail {
  readonly text: string;
  readonly written: boolean;
  /** The formats written, or refused: `text`, and `html` and `image` for a rich copy (the rich
   * clipboard). */
  readonly formats: readonly string[];
}
export interface PromptDetail {
  readonly round: number;
  readonly name: string | null;
  readonly instruction: string | null;
  readonly prompts: readonly { readonly text: string; readonly echo: boolean }[];
}
/** A policy or session notice. */
export interface NoticeDetail {
  /** SWP's `Notice.kind` (`clipboard_write`, `hyperlink`, `recording`, …), or the desktop's own
   *  (`clipboard_to_remote` for a paste too large). */
  readonly kind: string;
  readonly action: 'allowed' | 'blocked';
  /** A scheme, a reason (`policy`, `size`, `rate`, `unsupported`), …; null when none. */
  readonly detail: string | null;
}
/** The kinds of an agent's request for a person (`request_human`). */
export type LeaseRequestKind = 'captcha' | '2fa' | 'login' | 'approval' | 'other';
/**
 * A watched agent session's input lease: who acts on it, and the
 * agent's open request for a person. The attachment's own role under it is the status's `role`
 * (`controller` while this attachment drives), and a take-over names the status's `viewer`.
 */
export interface LeaseDetail {
  /** `agent`: the agent acts; `paused`: no one does; `person`: a watcher drives. */
  readonly state: 'agent' | 'paused' | 'person';
  /** The agent's open request for a person, or null. Its `reason` is the agent's words:
   *  untrusted text, to show as text and never as markup. */
  readonly request: { readonly kind: LeaseRequestKind; readonly reason: string } | null;
}
export interface TerminalSize {
  readonly cols: number;
  readonly rows: number;
}
export interface DesktopSize {
  readonly width: number;
  readonly height: number;
}

/** The events a session dispatches, each a `CustomEvent`. */
export interface SessionEventMap<Size> {
  status: CustomEvent<StatusDetail>;
  ready: CustomEvent<ReadyDetail>;
  resize: CustomEvent<Size>;
  clipboard: CustomEvent<ClipboardDetail>;
  error: CustomEvent<ErrorDetail>;
  prompt: CustomEvent<PromptDetail>;
  /** A policy or session notice: the worker's `Notice`s, and the session's own. */
  notice: CustomEvent<NoticeDetail>;
  /** What the session's files have to say, to the page in control: for its `FileMoves`. */
  files: CustomEvent<FilesNotice>;
  /** Who is attached, at each `Watchers`. */
  watchers: CustomEvent<WatchersDetail>;
  /** A watched agent session's lease, at its first `Lease` and at each change. */
  lease: CustomEvent<LeaseDetail>;
  /**
   * The escape chord (`escapeChord`, by default Ctrl+Alt+Shift+Enter, by `code`) was pressed while
   * the session had the keyboard. The chord isn't
   * sent and the keys it holds are released; then, unless a listener calls `preventDefault()`, the
   * session gives up the keyboard and its own full screen ends. Cancelable.
   */
  escape: CustomEvent<null>;
}

/** A message about files, as the page's `FileMoves` takes it. */
function filesNotice(m: FilesMessage): FilesNotice {
  switch (m.type) {
    case 'FilesCopied':
      return { type: 'copied', offer: m.offer, way: m.way as FileWay, count: m.count, names: m.names, bytes: m.bytes ?? null };
    case 'FilesGone':
      return { type: 'gone', offer: m.offer };
    case 'FilesWanted':
      return { type: 'wanted', transfer: m.transfer, file: m.file, offset: m.offset, until: m.until };
    case 'TransferChanged':
      return { type: 'changed', transfer: m.transfer, state: m.state, bytes: m.bytes, size: m.size ?? null };
    case 'FilesChanged':
      return { type: 'ways' };
    case 'FileNotice':
      return { type: 'notice', name: m.name ?? null, text: m.text };
  }
}

/** A session's internal options, under `INTERNAL` in its options: the recording player's, for
 * the desktop session it draws a desktop's recording with. */
export interface SessionInternals {
  /** The asset URLs, as the player has them. */
  readonly assets?: AssetUrls;
  /** A session that never connects: no net worker. A recording player's own desktop
   * display uses one. */
  readonly offline?: true;
}

/** The key of a session's internal options. */
export const INTERNAL: unique symbol = Symbol('salsa.internal');

/** Whether the errors' messages are in words: an embedder's page may show `ErrorDetail.message`.
 * Salsa's app says each failure in its own words, from the code and the detail's fields, and its
 * build leaves the words out (`__SALSA_CLIENT_WORDS__`, build.d.ts): there, a message is its code. */
const WORDS = typeof __SALSA_CLIENT_WORDS__ === 'undefined' || __SALSA_CLIENT_WORDS__;

/** What each error code says, for people. */
const MESSAGES: Record<string, string> = {
  unknown_target: 'There is no such target, or it may not be used',
  unknown_session: 'There is no such session to join',
  unauthenticated: 'The ticket source has no signed-in user',
  busy: 'The server is busy',
  launch_failed: 'The ticket could not be issued',
  ticket_refused: 'The server refused the ticket',
  ticket_source: 'The ticket source failed',
  ticket_invalid: 'The ticket source answered something that is not a ticket',
  trusted_types: "The page's Content-Security-Policy doesn't allow the salsa Trusted Types policy",
  wrong_kind: "The target is a desktop and this is a terminal, or the other way round: use the session (or element) for the target's kind",
  assets_failed:
    "The session's files didn't load from its assets base: check the base, that the page serves @salsa/client's dist/ there, and the page's Content-Security-Policy",
  forbidden: 'The ticket source refused this target',
  not_found: 'There is no such target, or it may not be used',
  adapter_failed: 'The connection to the target failed',
  signed_in_elsewhere: "The session was ended: the target's account signed in from somewhere else",
  display_failed: "The target's display failed",
  revoked: 'The session was ended: your access was revoked',
  access_revoked: 'The session was ended: access to its target was revoked',
  target_removed: 'The session was ended: its target was removed',
  ended_by_admin: 'The session was ended by an administrator',
  store_lost: "The session was ended: the server couldn't check that it was still allowed",
  node_lost: 'The session was ended: the server that held it stopped',
  gateway_fenced: "The server can't check access right now, and opens and rejoins nothing",
  at_capacity: 'The server is at capacity',
  certificate_mismatch: "The target's certificate isn't the one pinned for it, or none is pinned",
  target_unsupported: "The target's remote desktop server offers something Salsa doesn't speak",
  target_unreachable: "The target can't be reached",
};

/** A state's lease, or null when it has had no `Lease`. */
export function leaseDetail(state: SessionState): LeaseDetail | null {
  if (state.lease === undefined) return null;
  const r = state.leaseRequest;
  return { state: state.lease, request: r === undefined ? null : { kind: r.kind, reason: r.reason } };
}

/** Whether two leases say the same. */
function sameLease(a: LeaseDetail | null, b: LeaseDetail | null): boolean {
  if (a === null || b === null) return a === b;
  return a.state === b.state && a.request?.kind === b.request?.kind && a.request?.reason === b.request?.reason;
}

/** Why a `target_unsupported`'s target is, in the words its message ends with. */
const UNSUPPORTED: Record<string, string> = {
  legacy: 'its remote desktop server draws without the graphics pipeline, which only a full session shows',
  drawing: "its remote desktop server draws the screen in a way Salsa doesn't show yet",
};

/** What `code` says; for a `certificate_mismatch`, the certificate the target presented (`detail`:
 * its SHA-256, which its connection's certificate pin would be); for a `target_unsupported`, why
 * (`detail`: `legacy` or `drawing`); and for a `target_unreachable`, why (`detail`: `waiting` or
 * `offline`). An RDS broker's redirect's word, and a Proxmox console's, say nothing more here: the `error` event
 * carries them (`redirect`, `proxmox`). Without the words (`WORDS`), the code alone. */
export function messageFor(code: string, detail?: string): string {
  if (!WORDS) return code;
  const said = MESSAGES[code] ?? `The session failed: ${code}`;
  if (detail === undefined) return said;
  if (code === 'target_unreachable') {
    if (detail === 'offline') return `${said}: its Salsa client isn't connected`;
    return detail === 'waiting' ? `${said}: it waits for an administrator to admit it` : said;
  }
  if (code === 'target_unsupported') {
    const why = Object.hasOwn(UNSUPPORTED, detail) ? UNSUPPORTED[detail] : undefined;
    return why === undefined ? said : `${said}: ${why}`;
  }
  return `${said}: it presented the certificate SHA-256 ${detail}`;
}

/** The `error` event's detail for a session that failed with `code`: what it says, and what the
 * server said of why, when it did: the certificate the target presented, why the target is
 * unsupported or can't be reached, an RDS broker's redirect's word, or a Proxmox console's. */
export function errorDetail(code: string, state: SessionState | undefined): ErrorDetail {
  const { presented, unsupported, unreachable, redirect, proxmox } = state ?? {};
  return {
    code,
    message: messageFor(code, presented ?? unsupported ?? unreachable),
    ...(presented === undefined ? {} : { presented }),
    ...(unsupported === undefined ? {} : { unsupported }),
    ...(unreachable === undefined ? {} : { unreachable }),
    ...(redirect === undefined ? {} : { redirect }),
    ...(proxmox === undefined ? {} : { proxmox }),
  };
}

/** How long a disposed session's worker has to send its `Close`. */
const DISPOSE_GRACE_MS = 2000;

const IDLE: StatusDetail = {
  status: 'idle',
  session: null,
  recording: null,
  viewer: null,
  role: null,
  transport: null,
  path: null,
  error: null,
  exitStatus: null,
  exitSignal: null,
};

/** A terminal or a desktop session: the part they share. */
export abstract class SalsaSession<Size> extends EventTarget {
  /** @internal */
  protected readonly container: HTMLElement;
  /** @internal */
  protected readonly link: Link | null;
  /** @internal */
  protected readonly assets: AssetUrls;
  /** @internal A session that never connects (`SessionInternals.offline`): it has no link. */
  protected readonly offline: boolean;
  #keys: Promise<CryptoKeyPair> | null = null;
  /** The key pair, when it was made ahead of the session, with its public JWK. */
  #made: MadeKey | null = null;
  #transport: TransportMode;
  #net: NetState | null = null;
  #state: SessionState | null = null;
  #detail: StatusDetail = IDLE;
  /** An `open` or `join` asked, until the worker's state for it comes. */
  #pending = false;
  #localError: string | null = null;
  /** The local error shows: an open or join was asked after it. */
  #localShown = false;
  #readyArmed = false;
  /** Counts attachments begun and closes, so that an open still making its screen knows it was
   * closed or replaced. */
  #attach = 0;
  /** `close()` was called: the status reads `closed` until the worker's state is no longer busy. */
  #closing = false;
  /** The worker's state is the last attachment's: an open or join was asked since. */
  #stale = false;
  /** The last attachment failed here, before anything was posted (`assets_failed`). */
  #failure: string | null = null;
  #disposed = false;
  #visible = true;
  #watchers: WatchersDetail | null = null;
  #lease: LeaseDetail | null = null;
  #chordText = DEFAULT_ESCAPE_CHORD;
  #chord: EscapeChord = DEFAULT_CHORD;
  /** An own full screen (`fullscreen()`), for an embedder, and the element it is of. */
  #fullscreen: FullScreen | null = null;
  #fullscreenOf: Element | null = null;
  #fullscreenRefused = false;
  /** What `dispose()` undoes: the subclass's listeners and observers. */
  readonly #cleanup: (() => void)[] = [];

  /** @internal */
  constructor(container: HTMLElement, options: SessionOptions) {
    super();
    if (typeof options?.tickets !== 'function') throw new TypeError('a session needs options.tickets, a function');
    if (!(container instanceof HTMLElement)) throw new TypeError('a session needs a container element');
    this.container = container;
    const internals = (options as { [INTERNAL]?: SessionInternals })[INTERNAL];
    this.assets = internals?.assets ?? assetUrls(options.assets);
    this.#transport = transportMode(options.transport ?? null);
    this.offline = internals?.offline === true;
    if (this.offline) {
      this.link = null;
      return;
    }
    let link: Link | null = null;
    try {
      link = new Link(scriptUrl(this.assets.netWorker, this.assets.base), options.tickets);
    } catch (e) {
      console.warn('salsa: the net worker could not be made', e);
      this.#localError = 'trusted_types';
    }
    this.link = link;
    link?.listen((m) => this.#fromLink(m));
    if (link !== null) link.onloaderror = () => this.assetsFailed();
  }

  /** The screen's size: a terminal's columns and rows, a desktop's pixels. */
  abstract get size(): Size | null;
  /** Opens `target`: asks the ticket source, connects to the ticket's URL and sends `Open`. Throws
   * an `InvalidStateError` while the session is connecting, prompting, open or reconnecting. */
  abstract open(target: string): void;
  /** Joins the session `session`. */
  abstract join(session: string): void;
  /** Gives the keyboard to the session. */
  abstract focus(): void;
  /** Sends one chord (`Ctrl+Alt+Delete`, `Meta`, `Ctrl+C`) while open and controlling; a chord
   * that doesn't parse is a `RangeError`. */
  abstract sendKeys(chord: string): void;
  /** Pastes `text` into the session. */
  abstract paste(text: string): void;
  /** Puts `element` (default: the container) in full screen; rejects when the browser refuses. */
  abstract fullscreen(element?: Element): Promise<void>;

  /**
   * The escape chord: two or more of `Ctrl`, `Alt`, `Shift` and `Meta`, in
   * that order, each followed by `+`, then one key by its `KeyboardEvent.code` (never Tab or
   * Escape). Default `DEFAULT_ESCAPE_CHORD`. Live: the next key press reads it. A chord outside
   * the grammar is a `RangeError`, and the chord stays as it was.
   */
  get escapeChord(): string {
    return this.#chordText;
  }

  set escapeChord(chord: string) {
    this.#chord = parseEscapeChord(chord);
    this.#chordText = chord;
  }

  /**
   * Whether the host shows the session's container: false while it is hidden,
   * as a background tab's is. Default true. Live. A hidden session's lifecycle reads hidden
   * whatever the document's visibility is: a desktop presents nothing and tells the gateway
   * (`Visibility hidden`, then away after 60 s), and shown again presents at once. While its
   * container measures 0 × 0, a terminal proposes no size and an rdp desktop asks for none.
   */
  get visible(): boolean {
    return this.#visible;
  }

  set visible(visible: boolean) {
    const v = Boolean(visible);
    if (v === this.#visible) return;
    this.#visible = v;
    this.visibilityChanged(v);
  }

  /** @internal The host showed or hid the container. */
  protected visibilityChanged(_visible: boolean): void {}

  /** @internal Whether the container has no area to measure (hidden, or not laid out). */
  protected unmeasurable(): boolean {
    const box = this.container.getBoundingClientRect();
    return box.width === 0 || box.height === 0;
  }

  /** @internal The escape chord, parsed. */
  protected get chord(): EscapeChord {
    return this.#chord;
  }

  /** The session's status, its ids, its role, its transport and its error. */
  get status(): StatusDetail {
    return this.#detail;
  }

  /** Who is attached to this attachment, from its first `Watchers`; null before, or with none. */
  get watchers(): WatchersDetail | null {
    return this.#watchers;
  }

  /** A watched agent session's lease, from its first `Lease`; null before, or for a session that
   * isn't a watch of an agent's. */
  get lease(): LeaseDetail | null {
    return this.#lease;
  }

  /** @internal The worker's newest session state. */
  get state(): SessionState | null {
    return this.#state;
  }

  /** @internal The worker's newest connection state. */
  get net(): NetState | null {
    return this.#net;
  }

  /** @internal What the session's proof-of-possession key is, for Salsa's own
   * tests: never the key, only its kind and whether it can leave the browser. Null before the
   * session's first open or join made it. */
  async popKeyView(): Promise<{
    extractable: boolean;
    algorithm: string;
    namedCurve: string;
    usages: string[];
    exportError: string;
  } | null> {
    if (this.#keys === null) return null;
    const key = (await this.#keys).privateKey;
    let exportError = '';
    try {
      await crypto.subtle.exportKey('pkcs8', key);
    } catch (e) {
      exportError = e instanceof DOMException ? e.name : String(e);
    }
    return {
      extractable: key.extractable,
      algorithm: key.algorithm.name,
      namedCurve: (key.algorithm as EcKeyAlgorithm).namedCurve,
      usages: [...key.usages],
      exportError,
    };
  }

  /** Closes the session: the status becomes `closed`, and the ticket source's request, if any, is
   * aborted. The workers stay for the next `open`. */
  close(): void {
    if (this.#disposed) return;
    this.#attach += 1;
    this.#readyArmed = false;
    if (this.#pending || sessionBusy(this.#state?.status)) this.#closing = true;
    this.#pending = false;
    this.link?.post({ type: 'close' });
    this.#refresh();
  }

  /** Answers a `prompt` round. */
  answer(round: number, answers: readonly string[]): void {
    if (this.#disposed) return;
    this.link?.post({ type: 'answer', round, answers: [...answers] });
  }

  /** Closes the session, ends its workers and removes its DOM. */
  dispose(): void {
    if (this.#disposed) return;
    const attached = sessionBusy(this.#state?.status) || this.#pending;
    this.close();
    this.#disposed = true;
    for (const undo of this.#cleanup) undo();
    this.#cleanup.length = 0;
    this.#fullscreen?.dispose();
    this.#fullscreen = null;
    this.#fullscreenOf = null;
    this.disposeScreen();
    if (this.link === null) return;
    // The worker ends once its `Close` has gone (the session's state says closed), or after
    // DISPOSE_GRACE_MS: ended at once, the `Close` could be lost, and the server would keep the
    // slot for a resume until its linger ran out.
    const link = this.link;
    if (!attached) {
      link.dispose();
      return;
    }
    const timer = setTimeout(() => link.dispose(), DISPOSE_GRACE_MS);
    link.listen((m) => {
      if (m.type === 'session' && !sessionBusy(m.state.status)) {
        clearTimeout(timer);
        link.dispose();
      }
    });
  }

  /** @internal Whether `dispose()` ran. */
  protected get disposed(): boolean {
    return this.#disposed;
  }

  /** @internal Runs `undo` when the session is disposed. */
  protected onDispose(undo: () => void): void {
    this.#cleanup.push(undo);
  }

  /** @internal Adds `listener` to `target` until the session is disposed. */
  protected on<K extends keyof HTMLElementEventMap>(
    target: HTMLElement,
    type: K,
    listener: (e: HTMLElementEventMap[K]) => void,
    options: boolean | AddEventListenerOptions,
  ): void {
    target.addEventListener(type, listener, options);
    this.onDispose(() => target.removeEventListener(type, listener, options));
  }

  /** @internal Calls `changed` whenever `devicePixelRatio` changes (zoom, or a move to another
   * screen), until the session is disposed. */
  protected watchRatio(changed: () => void): void {
    let query: MediaQueryList | null = null;
    const watch = (): void => {
      query = matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      query.addEventListener('change', onChange, { once: true });
    };
    const onChange = (): void => {
      changed();
      watch();
    };
    watch();
    this.onDispose(() => query?.removeEventListener('change', onChange));
  }

  /** @internal Whether this attachment controls an open session. */
  protected controlling(): boolean {
    const s = this.#state;
    return s?.status === 'open' && s.role === 'controller';
  }

  /** @internal Throws unless an `open` or `join` may begin now; then arms `ready`. Returns the
   * attachment's number, for `current()`. An open names its `target`: the net worker is told at
   * once, and launches ahead of the `Open` (`SwpConnection.launchAhead`), and the host's ticket
   * source is asked from here at once too (`Link.launchAhead`). */
  protected beginAttach(target?: string): number {
    if (this.#disposed) throw new DOMException('the session was disposed', 'InvalidStateError');
    const s = this.#detail.status;
    if (s === 'connecting' || s === 'prompt' || s === 'open' || s === 'reconnecting') {
      throw new DOMException(`the session is ${s}`, 'InvalidStateError');
    }
    this.#readyArmed = true;
    this.#closing = false;
    this.#failure = null;
    const attach = ++this.#attach;
    if (this.#localError !== null) {
      this.#localShown = true;
      this.#refresh();
      return attach;
    }
    this.#pending = true;
    this.#stale = true;
    this.#ensureInit();
    if (target !== undefined && this.link !== null) {
      const link = this.link;
      // A session another drives has no key of its own: its worker asks as ever.
      if (this.#keys === null) link.post({ type: 'launchAhead', target });
      // A key made ahead: the ticket is asked for here and now.
      else if (this.#made !== null) link.launchAhead(target, this.#made.keys, this.#made.jwk);
      else void this.#keys.then((keys) => link.launchAhead(target, keys), () => {});
    }
    this.#refresh();
    return attach;
  }

  /** @internal Whether `attach` is still the attachment being made: not closed, replaced or
   * disposed since. */
  protected current(attach: number): boolean {
    return !this.#disposed && attach === this.#attach;
  }

  /** @internal Attachment `attach` couldn't be made here (its screen's WebAssembly didn't load):
   * it ends with `assets_failed`, and nothing was posted for it. */
  protected attachFailed(attach: number, e: unknown): void {
    if (!this.current(attach)) return;
    console.warn('salsa: the session could not be made', e);
    this.#pending = false;
    this.#readyArmed = false;
    this.#failure = 'assets_failed';
    this.#refresh();
  }

  /** @internal Whether `state` is an attachment of the other kind (a desktop for a terminal
   * session, or a terminal for a desktop one). Then it ends with `wrong_kind`, and is closed. */
  protected wrongKind(state: SessionState, desktop: boolean): boolean {
    if (state.status !== 'open' || (state.desktop === true) === desktop || this.#failure !== null) return false;
    this.#readyArmed = false;
    this.#failure = 'wrong_kind';
    this.link?.post({ type: 'close' });
    this.#refresh();
    return true;
  }

  /** @internal One of the session's workers didn't load: the session can't connect (the files
   * aren't at the assets base, or the page's CSP refuses them). An attachment being made ends. */
  protected assetsFailed(): void {
    if (this.#disposed || this.#localError !== null) return;
    this.#localError = 'assets_failed';
    if (this.#pending || sessionBusy(this.#state?.status)) {
      this.#localShown = true;
      this.#pending = false;
      this.#readyArmed = false;
      this.link?.post({ type: 'close' });
    }
    this.#refresh();
  }

  /** @internal Whether the session can't connect at all (its error is local). */
  protected get broken(): boolean {
    return this.#localError !== null || this.link === null;
  }

  /** @internal The session's own key pair, made once (or taken, where the page made one ahead:
   * workers.ts); the worker is set up with it, at once when the key is at hand. */
  #ensureInit(): void {
    if (this.link === null || this.link.inited) return;
    const link = this.link;
    if (this.#keys === null) {
      this.#made = sessionKey();
      if (this.#made !== null) {
        this.#keys = Promise.resolve(this.#made.keys);
        link.init(this.#made.keys, this.#transport);
        return;
      }
    }
    this.#keys ??= generatePopKey();
    void this.#keys.then(
      (keys) => link.init(keys, this.#transport),
      (e: unknown) => {
        console.warn('salsa: no proof-of-possession key', e);
        this.#localError = 'ticket_source';
        this.#localShown = true;
        this.#refresh();
      },
    );
  }

  /** @internal Fires `ready` once per open or join: the subclass calls it at its first picture. */
  protected firstPicture(): void {
    if (!this.#readyArmed || this.#state?.sessionId === undefined) return;
    this.#readyArmed = false;
    // The workers it took (workers.ts) are replaced now that it has opened.
    pictureShown();
    this.emit('ready', { session: this.#state.sessionId });
  }

  /** @internal Dispatches a `CustomEvent`. */
  protected emit(type: string, detail: unknown): void {
    this.dispatchEvent(new CustomEvent(type, { detail }));
  }

  /**
   * @internal The escape chord: dispatches the
   * cancelable `escape`, and unless a listener prevented its default, takes the focus out of the
   * session's container (its terminal, or the desktop's text field) and ends the session's own
   * full screen, a terminal's as a desktop's. True if the keyboard was given up.
   */
  protected escaped(): boolean {
    const given = this.dispatchEvent(new CustomEvent('escape', { detail: null, cancelable: true }));
    if (given) {
      const root = this.container.getRootNode() as Document | ShadowRoot;
      const active = root.activeElement;
      if (active instanceof HTMLElement && this.container.contains(active)) active.blur();
      this.leaveFullscreen();
    }
    return given;
  }

  /**
   * @internal An own full screen (for `fullscreen()`): `element` fills the screen, with
   * the keyboard locked where the browser allows, and the session takes the focus. `allowed` is
   * asked again once the browser has entered it. Rejects with `NotAllowedError` when the browser
   * refuses. The escape chord, `dispose()` and `leaveFullscreen()` end it, and so does the
   * browser's own way out.
   */
  protected async enterFullscreen(element: Element, allowed: () => boolean): Promise<void> {
    if (this.#fullscreenOf !== element) {
      this.#fullscreen?.dispose();
      this.#fullscreenOf = element;
      this.#fullscreen = new FullScreen(element, {
        entered: () => this.focus(),
        refused: () => {
          this.#fullscreenRefused = true;
        },
        allowed,
      });
    }
    this.#fullscreenRefused = false;
    await this.#fullscreen!.enter();
    if (this.#fullscreenRefused) throw new DOMException('the browser refused full screen', 'NotAllowedError');
  }

  /** @internal The keyboard lock of the session's own full screen while it is in one (the
   * test hook reads it). */
  get fullscreenLock(): 'keyboard' | 'fullscreen' | null {
    return this.#fullscreen?.lock ?? null;
  }

  /** @internal Ends the session's own full screen, if it is in one. */
  protected leaveFullscreen(): void {
    void this.#fullscreen?.exit();
  }

  /** @internal Takes the worker's newest connection state. */
  trackNet(net: NetState): void {
    this.#net = net;
    this.#refresh();
  }

  /** @internal Takes the worker's newest session state. */
  track(state: SessionState): void {
    const before = this.#state?.watchers;
    this.#state = state;
    this.#pending = false;
    this.#stale = false;
    if (this.#closing && !sessionBusy(state.status)) this.#closing = false;
    this.#refresh();
    const w = state.watchers;
    if (w === undefined) {
      this.#watchers = null;
    } else if (w !== before) {
      this.#watchers = watchersDetail(before, w);
      this.emit('watchers', this.#watchers);
    }
    const lease = leaseDetail(state);
    if (!sameLease(lease, this.#lease)) {
      this.#lease = lease;
      if (lease !== null) this.emit('lease', lease);
    }
  }

  /** Moves the session's files with `moves`, a `FileMoves` of this session: it hears what the
   * server says of them here, and after a break asks how each transfer is. */
  useFiles(moves: FileMoves): void {
    this.addEventListener('files', (e) => moves.notice((e as CustomEvent<FilesNotice>).detail));
    this.addEventListener('status', () => moves.refresh());
    void moves.offer().catch(() => {});
  }

  /** @internal Dispatches a `notice` event. */
  protected notice(kind: string, action: string, detail: string | null | undefined): void {
    this.emit('notice', { kind, action: action === 'allowed' ? 'allowed' : 'blocked', detail: detail ?? null });
  }

  /** @internal A message from an own link: the connection's and the session's state, prompts,
   * and the rest to the subclass. */
  #fromLink(m: FromWorker): void {
    if (this.#disposed) return;
    switch (m.type) {
      case 'state': {
        const prev = this.#net;
        this.trackNet(m.state);
        this.netChanged(m.state, prev);
        return;
      }
      case 'session': {
        const prev = this.#state;
        this.track(m.state);
        this.sessionChanged(m.state, prev);
        return;
      }
      case 'prompt':
        this.emit('prompt', promptDetail(m.prompt));
        return;
      case 'notice':
        this.notice(m.notice.kind, m.notice.action, m.notice.detail);
        return;
      case 'files':
        this.emit('files', filesNotice(m.message));
        return;
    }
    this.message(m);
  }

  /** @internal The subclass's own messages. */
  protected message(_m: FromWorker): void {}

  /** @internal The connection's state changed (an own link's). */
  protected netChanged(_net: NetState, _prev: NetState | null): void {}

  /** @internal The session's state changed (an own link's). */
  protected sessionChanged(_state: SessionState, _prev: SessionState | null): void {}

  /** @internal Removes the subclass's DOM and ends its workers. */
  protected disposeScreen(): void {}

  #refresh(): void {
    const next = this.#compute();
    const prev = this.#detail;
    if (
      next.status === prev.status &&
      next.session === prev.session &&
      next.viewer === prev.viewer &&
      next.role === prev.role &&
      next.transport === prev.transport &&
      next.path === prev.path &&
      next.error === prev.error &&
      next.exitStatus === prev.exitStatus &&
      next.exitSignal === prev.exitSignal
    ) {
      return;
    }
    this.#detail = next;
    this.emit('status', next);
    if (next.error !== null && next.error !== prev.error) {
      const state = this.#state?.error === next.error ? this.#state : undefined;
      this.emit('error', errorDetail(next.error, state));
    }
  }

  #compute(): StatusDetail {
    if (this.#localShown) return { ...IDLE, status: 'error', error: this.#localError };
    if (this.#failure !== null) return { ...IDLE, status: 'error', error: this.#failure };
    const net = this.#net;
    const transport = net?.transport ?? null;
    const path = net?.path ?? null;
    if (this.#pending) {
      return { ...IDLE, status: 'connecting', transport, path };
    }
    const s = this.#state;
    if (this.#closing && (this.#stale || s === null || sessionBusy(s.status))) {
      // Closed by the host: the worker's state catches up (its `Closed`, or the launch given up).
      const known = this.#stale ? null : s;
      return {
        status: 'closed',
        session: known?.sessionId ?? null,
        recording: known?.recording ?? known?.sessionId ?? null,
        viewer: known?.viewerId ?? null,
        role: known?.role ?? null,
        transport,
        path,
        error: null,
        exitStatus: known?.exitStatus ?? null,
        exitSignal: known?.exitSignal ?? null,
      };
    }
    if (s === null) return { ...IDLE, transport, path };
    let status: SessionStatus = s.status;
    if (s.status === 'open' && net?.status === 'reconnecting') status = 'reconnecting';
    return {
      status,
      session: s.sessionId ?? null,
      recording: s.recording ?? s.sessionId ?? null,
      viewer: s.viewerId ?? null,
      role: s.role ?? null,
      transport,
      path,
      error: s.error ?? null,
      exitStatus: s.exitStatus ?? null,
      exitSignal: s.exitSignal ?? null,
    };
  }
}

/** A prompt round as the `prompt` event carries it. */
export function promptDetail(p: PromptState): PromptDetail {
  return {
    round: p.round,
    name: p.name ?? null,
    instruction: p.instruction ?? null,
    prompts: p.prompts.map(({ text, echo }) => ({ text, echo })),
  };
}
