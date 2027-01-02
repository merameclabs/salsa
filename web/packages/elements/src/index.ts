// @salsa/elements: <salsa-terminal> and <salsa-desktop>, on @salsa/client's
// public entry only.
//
// - **The session** is made in the element's shadow root at `connect()`, from the element's
//   `tickets`, `assets` and `transport`, and opens `target`. Its events come out of the element as
//   `salsa-status`, `salsa-ready`, `salsa-resize`, `salsa-clipboard`, `salsa-error` and
//   `salsa-escape` (`CustomEvent`s that bubble and cross the shadow boundary; `salsa-escape` is
//   cancelable, and its `preventDefault()` keeps the keyboard in the session). Removing the element
//   from the document closes and disposes its session.
// - **The shadow root** is open, with `delegatesFocus`: focusing the element gives the keyboard to
//   the session. Its styles are an adopted (constructable) style sheet; nothing goes into the
//   document, and no global property is set.
// - **Size:** the host gives the element its size (`:host` is a block, 24rem tall unless the host
//   says otherwise). A terminal fits it, an rdp desktop asks for it, and a vnc desktop larger than
//   it is fitted to it (`zoom`), or scrolls in it at 100%. A terminal that doesn't control its
//   session (a `join()`'s viewer) keeps its controller's size, and scrolls in it when larger.
//   `--salsa-background` colours the box around the picture; `::part(screen)` is the drawing
//   surface. `--salsa-terminal-padding` (0 unless the host sets it) is room between a terminal's
//   text and the element's edges, on every side: the terminal fits the space inside it (the
//   room is the element's, which the app sets, so a host keeps its own).
// - **Theming**: the custom properties in `PROPERTIES` are all a host's theme sets,
//   and the embedder's guide lists each (`checks/embed/theme.py` holds the two lists together).
//   The `--salsa-terminal-*` colours are read when a terminal's session is made (`connect()`,
//   `join()`) and when a player loads a terminal's or an agent's recording, and again at
//   `refreshTheme()` and when the person's colour scheme (`prefers-color-scheme`) changes: a
//   terminal or a recording already shown takes them at once.
// - **What Salsa's own app needs**, for every embedder: the `salsa-prompt`,
//   `salsa-notice`, `salsa-watchers` and `salsa-details` events; the observed attributes `hidden`
//   (a background session: its session's `visible` is false), `escape-chord`, and a desktop's
//   `keyboard-layout`, `cmd-ctrl` and `muted` and a terminal's `screen-reader`, each applied to the
//   session made at `connect()` or `join()`, and the live ones at once; and `join()`, `answer()`
//   and `paste()`.
// - **The lease:** `salsa-lease` and `lease`, a watched agent session's input lease
//   and the agent's request for a person, for a host's Pause, Take over and Hand back.
// - **`<salsa-player>`** is a recording played by `@salsa/client`'s `RecordingPlayer`
//   from the host's `source`: headless, it draws the recording and its pointer and exposes its
//   state, position, duration and timeline, and the host draws the controls. `<salsa-terminal>`
//   gains the session's `gaps`, `revealGap()` and the `salsa-gap` event.
// - A desktop's `egress` attribute: the egress its session asks for
//   (`auto`, `v`, `rects`, `passthrough` or `stills`), read at the next `connect()` or `join()`.
// - **The elements with text and controls of their own** are each
//   fed by host functions so that the host's backend stays the only caller of Salsa's API:
//   `<salsa-targets>` (targets.ts), `<salsa-recordings>` (recordings.ts), `<salsa-confirmations>`
//   (confirmations.ts) and `<salsa-agent>` (agent.ts). What they share is ui.ts. The three lists are
//   also the entry `@salsa/elements/lists` (lists.ts), whose built file imports nothing (it has its own copy of @salsa/client's `shown`). Built,
//   this entry is one file that imports nothing but @salsa/client, with its own copy of the lists
//   (web/scripts/build-package.mjs).
// - A desktop's `aria-describedby` (the host's hint, say) describes
//   its text field, the one that has the keyboard, as the element references an id can't make.
// - A desktop's `zoom` attribute: `fit` (the default) or `100%`, live.
// - `<salsa-player>`'s `zoom`, a desktop's
//   recording's: `fit` (the default) or `100%`, live, as a desktop's.
// - A terminal's file transfers: `files` (the host's `FileSource`),
//   `upload()`, `download()` and the `salsa-transfer` event (files.ts).

import {
  type ClipboardDetail,
  type ClipboardFormats,
  DEFAULT_ESCAPE_CHORD,
  type DesktopDetails,
  type DesktopEgress,
  type DesktopSize,
  DesktopSession,
  type DesktopZoom,
  type ErrorDetail,
  type FileMove,
  FileMoves,
  type FilesAccess,
  type FilesCopied,
  type FileSource,
  type GapDetail,
  type KeyboardLayoutSetting,
  type LeaseDetail,
  type NoticeDetail,
  type PlayerSpeed,
  type PlayerState,
  type PlayerStateDetail,
  type PlayerTimeDetail,
  type PlayerTimelineDetail,
  parseEscapeChord,
  type PromptDetail,
  type ReadyDetail,
  type RecordingKind,
  RecordingPlayer,
  type RecordingSource,
  type SessionOptions,
  type StatusDetail,
  type TerminalGap,
  type TerminalSize,
  TerminalSession,
  type TerminalTheme,
  type TicketSource,
  type TimelineEntry,
  type Transport,
  type WatchersDetail,
} from '@salsa/client';

// The list elements (lists.ts), which importing this entry defines too, and the agent. The lists
// come first: the bundler writes modules in the order they are imported, and the agent's code,
// much like theirs (ui.ts's helpers, the confirmations' words), is then within gzip's reach of it
// (0.25 kB of salsa-elements.js gzipped, of 52.bundle's elements_js_kb).
export * from './lists.ts';
import { SalsaAgentElement } from './agent.ts';
import { type FileTransfer, type TransferDetail, Transfers } from './files.ts';
import { callable } from './ui.ts';

// A terminal's file transfers (embed-terminal-files).
export { type FileTransfer, MAX_FILE_BYTES, MAX_TRANSFERS, type TransferDetail, type TransferState } from './files.ts';
export {
  AGENT_MESSAGES,
  type AgentEvent,
  type AgentEvents,
  type AgentMessages,
  type AgentProvider,
  type AgentRun,
  type AgentSource,
  type AgentMoment,
  type AgentWatch,
  RUN_ENDED,
  SalsaAgentElement,
  type SalsaAgentElementEventMap,
  agentWatch,
} from './agent.ts';

/** `salsa-files`: the page's transfers in this session, oldest first, and what was copied on the
 * target (or saved on its Salsa drive) for the person to download. */
export interface FilesDetail {
  readonly list: readonly FileMove[];
  readonly copied: readonly FilesCopied[];
}

/** The events the elements dispatch, each a `CustomEvent` that bubbles and is composed. */
export interface SalsaElementEventMap<Size> {
  'salsa-status': CustomEvent<StatusDetail>;
  'salsa-ready': CustomEvent<ReadyDetail>;
  'salsa-resize': CustomEvent<Size>;
  'salsa-clipboard': CustomEvent<ClipboardDetail>;
  'salsa-error': CustomEvent<ErrorDetail>;
  /**
   * The escape chord (`escape-chord`, by default Ctrl+Alt+Shift+Enter) was pressed in the session.
   * Cancelable: `preventDefault()` keeps the
   * keyboard in the session; otherwise it gives it up and the element's own full screen ends, and
   * the host moves the focus on (to its toolbar, say), the documented way out of key capture.
   */
  'salsa-escape': CustomEvent<null>;
  /** A round of the target's sign-in questions: `answer(round, answers)` answers it. */
  'salsa-prompt': CustomEvent<PromptDetail>;
  /** A policy or session notice. */
  'salsa-notice': CustomEvent<NoticeDetail>;
  /** The session's files changed: a transfer of `fileMoves`, or what the target has to download. */
  'salsa-files': CustomEvent<FilesDetail>;
  /** Who is attached, at each change. */
  'salsa-watchers': CustomEvent<WatchersDetail>;
  /**
   * A watched agent session's input lease, at its first `Lease` and at each change:
   * who acts on it, and the agent's open request for a person (its reason
   * untrusted text). A host offers Pause, Take over and Hand back with the API's
   * `agent_session_lease`, a take-over naming the element's `status.viewer`.
   */
  'salsa-lease': CustomEvent<LeaseDetail>;
}

/** A desktop's events: the shared ones, and `salsa-details`. */
export interface SalsaDesktopElementEventMap extends SalsaElementEventMap<DesktopSize> {
  /** A member of the desktop's `details` changed. */
  'salsa-details': CustomEvent<DesktopDetails>;
}

/** A terminal's events: the shared ones, `salsa-gap` and `salsa-transfer`
 * (embed-terminal-files). */
export interface SalsaTerminalElementEventMap extends SalsaElementEventMap<TerminalSize> {
  /** A click on a `--- N lines skipped ---` marker: the recording and the gap it stands for. */
  'salsa-gap': CustomEvent<GapDetail>;
  /** A file transfer `upload()` or `download()` started, at each change: waiting, its progress,
   * and its end. */
  'salsa-transfer': CustomEvent<TransferDetail>;
}

/** The session's events the elements dispatch again, as `salsa-NAME`. */
const EVENTS = ['status', 'ready', 'resize', 'clipboard', 'error', 'escape', 'prompt', 'notice', 'watchers', 'lease', 'details', 'gap'] as const;

/** The attributes the elements observe. */
const OBSERVED = ['hidden', 'escape-chord', 'keyboard-layout', 'cmd-ctrl', 'muted', 'zoom', 'screen-reader'];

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

/** Salsa's design tokens, which the elements with text and controls of their own read
 * (`<salsa-targets>`, `<salsa-recordings>`, `<salsa-confirmations>`, `<salsa-agent>`); their text
 * takes the page's own font and colour: `PROPERTIES.tokens`. */
const TOKENS = {
  bg: '--salsa-color-bg',
  surface: '--salsa-color-surface',
  /** A field's background: when unset, `bg`. */
  sunken: '--salsa-color-sunken',
  text: '--salsa-color-text',
  textMuted: '--salsa-color-text-muted',
  border: '--salsa-color-border',
  /** The lines between rows and around cards: when unset, `border`. */
  borderSubtle: '--salsa-color-border-subtle',
  accent: '--salsa-color-accent',
  accentText: '--salsa-color-accent-text',
  /** Behind the person's own words in `<salsa-agent>`'s conversation. */
  accentSubtle: '--salsa-color-accent-subtle',
  danger: '--salsa-color-danger',
  /** The words on `danger`: `<salsa-agent>`'s Stop. */
  dangerText: '--salsa-color-danger-text',
  /** The status colours of `<salsa-agent>`: each a state's pill's words, on its `Subtle`. */
  dangerSubtle: '--salsa-color-danger-subtle',
  success: '--salsa-color-success',
  successSubtle: '--salsa-color-success-subtle',
  warning: '--salsa-color-warning',
  warningSubtle: '--salsa-color-warning-subtle',
  info: '--salsa-color-info',
  infoSubtle: '--salsa-color-info-subtle',
  focus: '--salsa-color-focus',
  fontFamilyMono: '--salsa-font-family-mono',
  fontSize1: '--salsa-font-size-1',
  space1: '--salsa-space-1',
  space2: '--salsa-space-2',
  space3: '--salsa-space-3',
  space4: '--salsa-space-4',
  radius: '--salsa-radius',
  /** A message's and a card's corners in `<salsa-agent>`. */
  radiusLg: '--salsa-radius-lg',
} as const;

/**
 * Every custom property an element reads, and what it is: the embedder's guide lists the same
 * (`checks/embed/theme.py`). Each name is written out in full here, where the check finds it.
 */
export const PROPERTIES = {
  /** The box around the picture, in each element. */
  background: '--salsa-background',
  /** An agent's marks over a watched desktop: their outline and badge. */
  agentMark: '--salsa-agent-mark',
  /** The room between a terminal's text and its element's edges, on every side, in the terminal's
   * background (a player's, in the box's): a CSS length, 0 unless the host sets it. The terminal's
   * columns and rows fit the space inside it. */
  terminalPadding: '--salsa-terminal-padding',
  /** A terminal's colours (`TerminalTheme`), by its names. */
  terminal: {
    foreground: '--salsa-terminal-foreground',
    background: '--salsa-terminal-background',
    cursor: '--salsa-terminal-cursor',
    black: '--salsa-terminal-black',
    red: '--salsa-terminal-red',
    green: '--salsa-terminal-green',
    yellow: '--salsa-terminal-yellow',
    blue: '--salsa-terminal-blue',
    magenta: '--salsa-terminal-magenta',
    cyan: '--salsa-terminal-cyan',
    white: '--salsa-terminal-white',
    brightBlack: '--salsa-terminal-bright-black',
    brightRed: '--salsa-terminal-bright-red',
    brightGreen: '--salsa-terminal-bright-green',
    brightYellow: '--salsa-terminal-bright-yellow',
    brightBlue: '--salsa-terminal-bright-blue',
    brightMagenta: '--salsa-terminal-bright-magenta',
    brightCyan: '--salsa-terminal-bright-cyan',
    brightWhite: '--salsa-terminal-bright-white',
  },
  /** Salsa's design tokens (`TOKENS`, above): a table for a host page's own code, which the
   * elements never read. A build that defines `__SALSA_ELEMENTS_HOST__` false (Salsa's app's,
   * whose pages read none of it) leaves it out. */
  tokens: (typeof __SALSA_ELEMENTS_HOST__ === 'undefined' || __SALSA_ELEMENTS_HOST__ ? TOKENS : {}) as typeof TOKENS,
} as const satisfies { background: string; agentMark: string; terminalPadding: string; terminal: Required<{ [K in keyof TerminalTheme]: string }>; tokens: Record<string, string> };

/**
 * The terminal's colours that `element`'s style gives it (the host's theme, inherited), by the
 * `--salsa-terminal-*` properties: those it doesn't set are left out, and so Salsa's. Each is
 * resolved as the `color` of a probe in the element's shadow root, so that what means something
 * only on an element (`currentcolor`, the element's text colour; `light-dark()`, by its
 * `color-scheme`) is the colour it is there; the client paints the rest into sRGB. A value that
 * isn't a colour is passed on as it is, for the client to refuse and name.
 */
function terminalTheme(element: HTMLElement): TerminalTheme {
  const style = getComputedStyle(element);
  const theme: Record<string, string> = {};
  const probe = document.createElement('span');
  probe.hidden = true;
  element.shadowRoot!.append(probe);
  try {
    const computed = getComputedStyle(probe);
    for (const [name, property] of Object.entries(PROPERTIES.terminal)) {
      const value = style.getPropertyValue(property).trim();
      if (value === '') continue;
      probe.style.color = '';
      probe.style.color = value;
      theme[name] = probe.style.color === '' ? value : computed.color;
    }
  } finally {
    probe.remove();
  }
  return theme;
}

/** `prefers-color-scheme: dark`, watched by the elements that draw a terminal while they are in a
 * document: a host's theme that follows it (`light-dark()`, a media query) changes with it. */
let scheme: MediaQueryList | null = null;
function colorScheme(): MediaQueryList {
  scheme ??= matchMedia('(prefers-color-scheme: dark)');
  return scheme;
}

/** The style both elements' shadow roots adopt, made once. */
let sheet: CSSStyleSheet | null = null;
function style(): CSSStyleSheet {
  if (sheet !== null) return sheet;
  sheet = new CSSStyleSheet();
  sheet.replaceSync(`
:host { display: block; position: relative; height: 24rem; overflow: hidden; contain: content; }
:host([hidden]) { display: none; }
.box { position: absolute; inset: 0; background: var(--salsa-background, #1a1b26); }
.session { position: absolute; inset: 0; }
.terminal { overflow: hidden; padding: var(--salsa-terminal-padding, 0); }
/* Only the controller's terminal (a watch's holder's too) fits its box: any other keeps the size
   it was given, and its box scrolls to show all of it. */
.terminal:not([data-role="controller"]), .desktop { overflow: auto; }
.typeahead-overlay { position: absolute; pointer-events: none; }
.desktop canvas { display: block; image-rendering: pixelated; outline: none; }
.desktop canvas[hidden], .session[hidden] { display: none; }
.desktop-input { position: absolute; top: 0; left: 0; width: 1px; height: 1px; margin: 0; padding: 0;
  border: 0; outline: none; resize: none; overflow: hidden; opacity: 0; color: transparent;
  background: transparent; caret-color: transparent; pointer-events: none; }
.pointer-layer { position: absolute; overflow: hidden; pointer-events: none; }
.pointer-overlay { position: absolute; inset: 0; z-index: 1; }
.pointer-invert { mix-blend-mode: difference; }
.player { overflow: auto; }
:host(:not([kind="desktop"])) .player { padding: var(--salsa-terminal-padding, 0); }
.player canvas { display: block; outline: none; }
.player canvas[hidden] { display: none; }
:host(:fullscreen) { height: 100%; }
`);
  return sheet;
}

type AnySession = TerminalSession | DesktopSession;

/** `egress`'s values. */
const EGRESS_SETTINGS: readonly string[] = ['auto', 'v', 'rects', 'passthrough', 'stills'];

/** `keyboard-layout`'s values: `auto`, `translated`, and the layouts' ids. */
const LAYOUT_SETTINGS: readonly string[] = ['auto', 'translated', 'us', 'gb', 'de', 'fr', 'es', 'it', 'se', 'jp'];

/** What both elements share: the attributes, the ticket source, the session and its events. */
abstract class SalsaElement extends HTMLElement {
  static get observedAttributes(): string[] {
    return OBSERVED;
  }

  #tickets: TicketSource | null = null;
  /** The bad `escape-chord` value last warned about, so that each warns once. */
  #warned: string | null = null;
  #session: AnySession | null = null;
  readonly #box: HTMLDivElement;

  /** @internal `kind` is the session's: `terminal` or `desktop`. */
  constructor(kind: 'terminal' | 'desktop') {
    super();
    const root = this.attachShadow({ mode: 'open', delegatesFocus: true });
    root.adoptedStyleSheets = [style()];
    // The box around the picture (`--salsa-background`), and in it the session's container.
    const frame = document.createElement('div');
    frame.className = 'box';
    this.#box = document.createElement('div');
    this.#box.className = `session ${kind}`;
    frame.append(this.#box);
    root.append(frame);
    // The box scrolls a desktop larger than the element, and Chromium makes a scroller focusable:
    // focus that lands on it (the host's focus(), through delegatesFocus, or Tab) goes on to the
    // session, which gives the keyboard to its own field.
    this.#box.addEventListener('focus', () => this.#session?.focus());
    for (const type of ['dragover', 'drop'] as const) {
      this.addEventListener(type, (e) => {
        if (!this.fileDrop || !e.dataTransfer?.types.includes('Files')) return;
        e.preventDefault();
        if (type === 'drop') this.fileMoves?.drop(e.dataTransfer).catch(console.warn);
      });
    }
  }

  /** @internal A new session in `box`, with the element's settings (an empty `assets` is the
   * default). */
  protected abstract make(box: HTMLDivElement, options: SessionOptions): AnySession;

  /** @internal Opens `target` on `session`. */
  protected abstract start(session: AnySession, target: string): void;

  /** @internal Applies the element's attributes to `session`: all of them for a new one, or the
   * one named. */
  protected configure(session: AnySession, name: string | null): void {
    if (name === null || name === 'hidden') session.visible = !this.hidden;
    if (name === null || name === 'escape-chord') session.escapeChord = this.escapeChord;
  }

  /** @internal An observed attribute changed: the live ones reach the session at once. */
  attributeChangedCallback(name: string): void {
    const session = this.#session;
    if (session !== null) this.configure(session, name);
  }

  /**
   * The escape chord: the attribute `escape-chord`, by `@salsa/client`'s grammar (two or
   * more of Ctrl, Alt, Shift and Meta, in that order, then one key by its `KeyboardEvent.code`),
   * which its `parseEscapeChord` checks here before a session reads it. Default
   * `Ctrl+Alt+Shift+Enter`. A bad attribute value reads as the default, with one console warning;
   * setting a bad value is the library's `RangeError`, even before a session exists. Live.
   */
  get escapeChord(): string {
    const value = this.getAttribute('escape-chord');
    if (value === null) return DEFAULT_ESCAPE_CHORD;
    try {
      parseEscapeChord(value);
      return value;
    } catch {
      if (this.#warned !== value) {
        this.#warned = value;
        console.warn(`<${this.localName}>: escape-chord ${JSON.stringify(value)} isn't a chord; using ${DEFAULT_ESCAPE_CHORD}`);
      }
      return DEFAULT_ESCAPE_CHORD;
    }
  }

  set escapeChord(value: string) {
    parseEscapeChord(value);
    this.setAttribute('escape-chord', value);
  }

  #moves: FileMoves | null = null;

  /**
   * How the page reaches its sessions' files: `@salsa/client`'s `fileGrantAccess`, with a file grant
   * the host's backend asks for (`embed_files`). Null (the default) moves none through `fileMoves`.
   */
  fileAccess: FilesAccess | null = null;

  /**
   * The open session's files (`FileMoves`): uploads and downloads of any size, by every way its
   * target has, and the target's folders. Null without an open session or a `fileAccess`. It is the
   * session's: another is made for the next. `salsa-files` says each change of its `list` and of
   * its `copied`.
   */
  get fileMoves(): FileMoves | null {
    const { session, status } = this.status;
    if (this.fileAccess === null || session === null || (status !== 'open' && status !== 'reconnecting')) return null;
    if (this.#moves?.session === session) return this.#moves;
    this.#moves?.close();
    const moves = new FileMoves(session, this.fileAccess);
    const tell = () => this.dispatchEvent(new CustomEvent('salsa-files', { detail: { list: moves.list, copied: moves.copied }, bubbles: true, composed: true }));
    moves.addEventListener('change', tell);
    moves.addEventListener('copied', tell);
    this.#session?.useFiles(moves);
    return (this.#moves = moves);
  }

  /** Whether files dropped on the element are uploaded (`fileMoves.drop`): the boolean attribute
   * `file-drop`. */
  get fileDrop(): boolean {
    return this.hasAttribute('file-drop');
  }

  set fileDrop(on: boolean) {
    this.toggleAttribute('file-drop', Boolean(on));
  }

  /** Who is attached to the session, or null. */
  get watchers(): WatchersDetail | null {
    return this.#session?.watchers ?? null;
  }

  /** A watched agent session's lease, or null. */
  get lease(): LeaseDetail | null {
    return this.#session?.lease ?? null;
  }

  /** The target `connect()` opens. */
  get target(): string {
    return this.getAttribute('target') ?? '';
  }

  set target(value: string) {
    this.setAttribute('target', String(value));
  }

  /** Where @salsa/client's `dist/` files are served, on the page's origin; empty is the
   * package's default (the directory of `salsa-client.js`). */
  get assets(): string {
    return this.getAttribute('assets') ?? '';
  }

  set assets(value: string) {
    this.setAttribute('assets', String(value));
  }

  /** `auto` (the default), `webtransport` or `wss`; any other value reads as `auto`. */
  get transport(): Transport {
    const value = this.getAttribute('transport');
    return value === 'webtransport' || value === 'wss' ? value : 'auto';
  }

  set transport(value: Transport) {
    this.setAttribute('transport', String(value));
  }

  /** The host's ticket source: asked for a ticket for each attachment. */
  get tickets(): TicketSource | null {
    return this.#tickets;
  }

  set tickets(value: TicketSource | null) {
    callable(value, 'tickets');
    this.#tickets = value;
  }

  /** The session's status, `idle` before the first `connect()`. */
  get status(): StatusDetail {
    return this.#session?.status ?? IDLE;
  }

  /** @internal The library's session, while there is one. */
  protected get current(): AnySession | null {
    return this.#session;
  }

  /** Makes a session in the shadow root and opens `target`. A `TypeError` without `tickets` or
   * `target`; an `InvalidStateError` while one is connecting or open. */
  connect(): void {
    const tickets = this.#needTickets('connect');
    const target = this.target;
    if (target === '') throw new TypeError(`<${this.localName}> needs a target to connect`);
    this.#attach(tickets, (session) => this.start(session, target));
  }

  /** As `connect()`, but joins the session `session`: a `TypeError` without `tickets`,
   * an `InvalidStateError` while one is connecting or open. */
  join(session: string): void {
    const tickets = this.#needTickets('join');
    if (typeof session !== 'string' || session === '') throw new TypeError(`<${this.localName}>.join() needs a session id`);
    this.#attach(tickets, (s) => s.join(session));
  }

  /** Answers a `salsa-prompt` round. */
  answer(round: number, answers: readonly string[]): void {
    this.#session?.answer(round, answers);
  }

  /** Pastes `text` into the session, as the library's `paste`. */
  paste(text: string): void {
    this.#session?.paste(text);
  }

  #needTickets(what: string): TicketSource {
    const tickets = this.#tickets;
    if (tickets === null) throw new TypeError(`<${this.localName}> needs tickets, a TicketSource, to ${what}`);
    return tickets;
  }

  #attach(tickets: TicketSource, begin: (session: AnySession) => void): void {
    const current = this.#session;
    if (current !== null) {
      const s = current.status.status;
      if (s === 'connecting' || s === 'prompt' || s === 'open' || s === 'reconnecting') {
        throw new DOMException(`<${this.localName}>'s session is ${s}`, 'InvalidStateError');
      }
      // A closed or failed session makes way for a new one, with the element's settings now.
      this.#drop();
    }
    const session = this.make(this.#box, { tickets, transport: this.transport, assets: this.assets });
    for (const name of EVENTS) {
      session.addEventListener(name, (e: Event) => {
        if (this.#session !== session) return;
        const detail = (e as CustomEvent).detail as unknown;
        // `escape` is cancelable, and a host's preventDefault() reaches the session's own event.
        const again = new CustomEvent(`salsa-${name}`, { detail, bubbles: true, composed: true, cancelable: e.cancelable });
        if (!this.dispatchEvent(again)) e.preventDefault();
      });
    }
    // Its files from when it is open: what the server says of them before then is none.
    session.addEventListener('status', () => void this.fileMoves);
    this.#session = session;
    this.configure(session, null);
    begin(session);
  }

  /** Closes the session. */
  close(): void {
    this.#session?.close();
  }

  /** Sends one chord (`Ctrl+Alt+Delete`, `Meta`, `Ctrl+C`), as the library's `sendKeys`. */
  sendKeys(chord: string): void {
    this.#session?.sendKeys(chord);
  }

  /** The element itself, full screen, with the keyboard locked where the browser allows it. */
  fullscreen(): Promise<void> {
    const session = this.#session;
    if (session === null) return this.requestFullscreen();
    return session.fullscreen(this);
  }

  /** @internal Removing the element ends its session. */
  disconnectedCallback(): void {
    this.#drop();
  }

  #drop(): void {
    const session = this.#session;
    this.#session = null;
    session?.dispose();
    this.#moves?.close();
    this.#moves = null;
  }
}

/** `<salsa-terminal>`: a terminal session. */
export class SalsaTerminalElement extends SalsaElement {
  constructor() {
    super('terminal');
  }

  /** @internal */
  protected make(box: HTMLDivElement, options: SessionOptions): TerminalSession {
    return new TerminalSession(box, { ...options, theme: terminalTheme(this) });
  }

  /** @internal */
  protected start(session: AnySession, target: string): void {
    session.open(target);
  }

  /** The library's session, while there is one. */
  get session(): TerminalSession | null {
    return this.current as TerminalSession | null;
  }

  readonly #refresh = (): void => this.refreshTheme();

  /** Reads the `--salsa-terminal-*` colours again, and gives them to the open terminal: a host
   * calls it after it changes its theme (a class on its root, say). A change of the person's
   * colour scheme calls it by itself. Without a session it does nothing: the next `connect()` or
   * `join()` reads them. */
  refreshTheme(): void {
    this.session?.setTheme(terminalTheme(this));
  }

  /** @internal */
  connectedCallback(): void {
    colorScheme().addEventListener('change', this.#refresh);
  }

  /** @internal Removing the element ends its session, and cancels its file transfers. */
  override disconnectedCallback(): void {
    colorScheme().removeEventListener('change', this.#refresh);
    this.#transfers?.cancelAll();
    super.disconnectedCallback();
  }

  #files: FileSource | null = null;
  // (Salsa's own app moves files with `fileMoves` alone: its build has none of this.)
  readonly #transfers = (typeof __SALSA_ELEMENTS_HOST__ === 'undefined' || __SALSA_ELEMENTS_HOST__
    ? new Transfers((detail) => {
        this.dispatchEvent(new CustomEvent('salsa-transfer', { detail, bubbles: true, composed: true }));
      })
    : null) as Transfers;

  /**
   * The host's file source (embed-terminal-files): what moves the files `upload()` and
   * `download()` ask for. `@salsa/client`'s `fileGrantSource` moves them with Salsa itself, with a
   * file grant the host's backend asks for (`embed_files`). Null (the default) moves none.
   */
  get files(): FileSource | null {
    return this.#files;
  }

  set files(value: FileSource | null) {
    if (value !== null && (typeof value?.upload !== 'function' || typeof value?.download !== 'function')) {
      throw new TypeError('files is a FileSource, {upload, download}, or null');
    }
    this.#files = value;
  }

  /**
   * Uploads `file` to `path` on the session's target (a path that isn't absolute is in the
   * account's home folder; a file there is replaced), through `files`. `salsa-transfer` says it
   * at each change, as the returned transfer's `ended` does at its end. At most 4 go at once, the
   * rest wait. The file goes as one request, which a broken connection ends: `fileMoves` sends
   * parts and goes on by itself. A `TypeError` without `files`, a `file` or a `path`; an
   * `InvalidStateError` without an open session.
   */
  upload(file: Blob, path: string): FileTransfer {
    if (!(file instanceof Blob)) throw new TypeError('<salsa-terminal>.upload() needs a file, a Blob');
    const [source, session] = this.#movable('upload', path);
    return this.#transfers.upload(source, session, file, path);
  }

  /**
   * Downloads `path` on the session's target through `files`: once done, its `salsa-transfer`
   * (and `ended`) has the file's bytes as `file`, for the host to save: it is held in the page's
   * memory, which `fileMoves.download()` never does. As `upload()`, otherwise.
   */
  download(path: string): FileTransfer {
    const [source, session] = this.#movable('download', path);
    return this.#transfers.download(source, session, path);
  }

  #movable(what: string, path: string): [FileSource, string] {
    const source = this.#files;
    if (source === null) throw new TypeError(`<salsa-terminal> needs files, a FileSource, to ${what}`);
    if (typeof path !== 'string' || path === '') throw new TypeError(`<salsa-terminal>.${what}() needs a path`);
    const { status, session } = this.status;
    if (session === null || (status !== 'open' && status !== 'reconnecting')) {
      throw new DOMException(`<salsa-terminal> has no open session to ${what} in`, 'InvalidStateError');
    }
    return [source, session];
  }

  /** Gives the keyboard to the terminal. Before its terminal is made (a `focus()` just after
   * `connect()`), nothing in the shadow root takes it: the session does when the terminal is made,
   * unless the focus has moved meanwhile. */
  override focus(options?: FocusOptions): void {
    super.focus(options);
    this.session?.focus();
  }

  /** The terminal's columns and rows, once it has a geometry. */
  get size(): TerminalSize | null {
    return this.session?.size ?? null;
  }

  /** Screen-reader mode: the boolean attribute `screen-reader`. Live. */
  get screenReader(): boolean {
    return this.hasAttribute('screen-reader');
  }

  set screenReader(on: boolean) {
    this.toggleAttribute('screen-reader', Boolean(on));
  }

  /** @internal */
  protected override configure(session: AnySession, name: string | null): void {
    super.configure(session, name);
    if (name === null || name === 'screen-reader') (session as TerminalSession).screenReader = this.screenReader;
  }

  /** The gaps the session received, oldest first: the lines its skipped-lines markers stand for. */
  get gaps(): readonly TerminalGap[] {
    return this.session?.gaps ?? [];
  }

  /** Brings the marker of `gaps[index]` into view: the middle of its line in client coordinates,
   * or null when the marker isn't in the terminal's buffer. */
  revealGap(index: number): { readonly x: number; readonly y: number } | null {
    return this.session?.revealGap(index) ?? null;
  }
}

/** `addEventListener` typed by SalsaTerminalElementEventMap (a declaration alone: the element's is HTMLElement's). */
export interface SalsaTerminalElement {
  addEventListener<K extends keyof SalsaTerminalElementEventMap>(type: K, listener: (this: SalsaTerminalElement, ev: SalsaTerminalElementEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
  addEventListener<K extends keyof HTMLElementEventMap>(type: K, listener: (this: SalsaTerminalElement, ev: HTMLElementEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
  addEventListener(type: string, listener: EventListenerOrEventListenerObject, options?: boolean | AddEventListenerOptions): void;
}

/** `<salsa-desktop>`: a desktop session (vnc; an rdp target's element has `protocol="rdp"`). */
export class SalsaDesktopElement extends SalsaElement {
  static override get observedAttributes(): string[] {
    return [...OBSERVED, 'aria-describedby', 'follow-along'];
  }

  constructor() {
    super('desktop');
  }

  /** `vnc` (the default) or `rdp`: an rdp desktop asks for the element's size, and follows it. */
  get protocol(): 'vnc' | 'rdp' {
    return this.getAttribute('protocol') === 'rdp' ? 'rdp' : 'vnc';
  }

  set protocol(value: 'vnc' | 'rdp') {
    this.setAttribute('protocol', String(value));
  }

  /** @internal The session asks for the element's egress. */
  protected make(box: HTMLDivElement, options: SessionOptions): DesktopSession {
    return new DesktopSession(box, { ...options, egress: this.egress });
  }

  /** @internal The element's protocol decides the open. */
  protected start(session: AnySession, target: string): void {
    (session as DesktopSession).open(target, this.protocol);
  }

  /** The library's session, while there is one. */
  get session(): DesktopSession | null {
    return this.current as DesktopSession | null;
  }

  /** Gives the keyboard to the desktop: to its keyboard input, past an agent's marks' X's, which
   * come before it in the shadow root for Tab (delegatesFocus would pick the first of them). */
  override focus(options?: FocusOptions): void {
    const session = this.session;
    if (session === null) super.focus(options);
    else session.focus();
  }

  /** The element full screen, as `fullscreen()`, where a click on the desktop then locks the
   * pointer to it: the library's `fullscreen(element, {pointerLock: true})`. */
  lockPointer(): Promise<void> {
    return this.session?.fullscreen(this, { pointerLock: true }) ?? this.requestFullscreen();
  }

  /** Pastes a clipboard's formats into the desktop, as the library's `pasteFormats`: its text,
   * and its HTML and PNG (the rich clipboard). */
  pasteFormats(formats: ClipboardFormats): void {
    this.session?.pasteFormats(formats);
  }

  /** The desktop's size in desktop pixels, once it has presented. */
  get size(): DesktopSize | null {
    return this.session?.size ?? null;
  }

  /** The egress the desktop asks for: the attribute `egress`, `auto` (the
   * default: the library chooses; another value reads as it), `v`, `rects` (lossless),
   * `passthrough`, or `stills` (for a join). Read at the next `connect()` or `join()`. */
  get egress(): DesktopEgress {
    const value = this.getAttribute('egress');
    return value !== null && EGRESS_SETTINGS.includes(value) ? (value as DesktopEgress) : 'auto';
  }

  set egress(value: DesktopEgress) {
    this.setAttribute('egress', String(value));
  }

  /** The keyboard layout an rdp desktop opens with: the attribute `keyboard-layout`,
   * `auto` (the default; another value reads as it), `translated` or a layout id. Read at the next
   * `connect()`. */
  get keyboardLayout(): KeyboardLayoutSetting {
    const value = this.getAttribute('keyboard-layout');
    return value !== null && LAYOUT_SETTINGS.includes(value) ? (value as KeyboardLayoutSetting) : 'auto';
  }

  set keyboardLayout(value: KeyboardLayoutSetting) {
    this.setAttribute('keyboard-layout', String(value));
  }

  /** Whether Cmd acts as Ctrl: the attribute `cmd-ctrl`, `auto` (the default: on for an
   * Apple platform; another value reads as it), `on` or `off`. Live. */
  get cmdCtrl(): 'auto' | 'on' | 'off' {
    const value = this.getAttribute('cmd-ctrl');
    return value === 'on' || value === 'off' ? value : 'auto';
  }

  set cmdCtrl(value: 'auto' | 'on' | 'off') {
    this.setAttribute('cmd-ctrl', String(value));
  }

  /** Whether the sound is muted: the boolean attribute `muted`. Live. */
  get muted(): boolean {
    return this.hasAttribute('muted');
  }

  set muted(on: boolean) {
    this.toggleAttribute('muted', Boolean(on));
  }

  /** The desktop's zoom: the attribute `zoom`, `fit` (the default: a desktop
   * larger than the element is scaled down to fit it; another value reads as it) or `100%`
   * (it scrolls in the element). Live. */
  get zoom(): DesktopZoom {
    return this.getAttribute('zoom') === '100%' ? '100%' : 'fit';
  }

  set zoom(value: DesktopZoom) {
    this.setAttribute('zoom', String(value));
  }

  /** Follow along: the boolean attribute `follow-along`, as the
   * library's `followAlong`: a watched agent's pointer actions show their target first, and go
   * 600 ms later. Live. */
  get followAlong(): boolean {
    return this.hasAttribute('follow-along');
  }

  set followAlong(on: boolean) {
    this.toggleAttribute('follow-along', Boolean(on));
  }

  /** The desktop's egress, display, keyboard and sound, or null without a session. */
  get details(): DesktopDetails | null {
    return this.session?.details ?? null;
  }

  /** @internal */
  protected override configure(session: AnySession, name: string | null): void {
    super.configure(session, name);
    const desktop = session as DesktopSession;
    if (name === null || name === 'keyboard-layout') desktop.keyboardLayout = this.keyboardLayout;
    if (name === null || name === 'cmd-ctrl') {
      const c = this.cmdCtrl;
      desktop.cmdCtrl = c === 'auto' ? /Mac|iPhone|iPad|iPod/.test(navigator.platform) : c === 'on';
    }
    if (name === null || name === 'muted') desktop.muted = this.muted;
    if (name === null || name === 'zoom') desktop.zoom = this.zoom;
    if (name === null || name === 'follow-along') desktop.followAlong = this.followAlong;
    if (name === null || name === 'aria-describedby') this.#describeInput();
  }

  /** The desktop's text field, which has the keyboard, is described by what describes the
   * element (its `aria-describedby`, ids in the element's own tree): an id can't reach out of the
   * shadow root, so the field takes the elements themselves. */
  #describeInput(): void {
    const input = this.shadowRoot?.querySelector('.desktop-input');
    if (!(input instanceof HTMLElement)) return;
    // Out of a document (connect() before the element is placed), the root is an element, with no
    // ids to look up.
    const root = this.getRootNode();
    if (!(root instanceof Document || root instanceof ShadowRoot)) return;
    const ids = (this.getAttribute('aria-describedby') ?? '').split(/\s+/).filter((id) => id !== '');
    const described = ids.map((id) => root.getElementById(id)).filter((e): e is HTMLElement => e !== null);
    (input as HTMLElement & { ariaDescribedByElements: Element[] | null }).ariaDescribedByElements = described.length === 0 ? null : described;
  }
}

/** `addEventListener` typed by SalsaDesktopElementEventMap (a declaration alone: the element's is HTMLElement's). */
export interface SalsaDesktopElement {
  addEventListener<K extends keyof SalsaDesktopElementEventMap>(type: K, listener: (this: SalsaDesktopElement, ev: SalsaDesktopElementEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
  addEventListener<K extends keyof HTMLElementEventMap>(type: K, listener: (this: SalsaDesktopElement, ev: HTMLElementEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
  addEventListener(type: string, listener: EventListenerOrEventListenerObject, options?: boolean | AddEventListenerOptions): void;
}

/** `<salsa-player>`'s events, each the player's own, bubbling and composed. */
export interface SalsaPlayerElementEventMap {
  'salsa-player-state': CustomEvent<PlayerStateDetail>;
  'salsa-player-time': CustomEvent<PlayerTimeDetail>;
  'salsa-player-timeline': CustomEvent<PlayerTimelineDetail>;
}

/** The attributes `<salsa-player>` observes. */
const PLAYER_OBSERVED = ['recording', 'kind', 'assets', 'hidden', 'zoom'];
const KINDS: readonly string[] = ['terminal', 'agent', 'desktop'];
const SPEEDS: readonly number[] = [1, 2, 4, 8, 16];

/**
 * `<salsa-player>`: a recording, played from the host's `source`. Headless:
 * it draws the recording (`::part(screen)`), a desktop's pointer (`::part(pointer)`) and the fields
 * an agent's `type_secret` typed into, greyed (`::part(blanks)`), and has no control and no text;
 * the host draws its own from the element's state, position, duration and timeline and its events.
 * `hidden` pauses a playing player; removing the element disposes it. A desktop's recording shows
 * at `zoom`: fitted to the element's box by default, or at 100%.
 */
export class SalsaPlayerElement extends HTMLElement {
  static get observedAttributes(): string[] {
    return PLAYER_OBSERVED;
  }

  #source: RecordingSource | null = null;
  #player: RecordingPlayer | null = null;
  #speed: PlayerSpeed = 1;
  /** The player's recording is a terminal's or an agent's, which takes a theme. */
  #themed = false;
  readonly #box: HTMLDivElement;

  constructor() {
    super();
    const root = this.attachShadow({ mode: 'open' });
    root.adoptedStyleSheets = [style()];
    const frame = document.createElement('div');
    frame.className = 'box';
    this.#box = document.createElement('div');
    this.#box.className = 'session player';
    frame.append(this.#box);
    root.append(frame);
  }

  /** The recording's id: the attribute `recording`, `''` until set. */
  get recording(): string {
    return this.getAttribute('recording') ?? '';
  }

  set recording(value: string) {
    this.setAttribute('recording', String(value));
  }

  /** The attribute `kind`: `terminal`, `agent` or `desktop`; null for anything else. */
  get kind(): RecordingKind | null {
    const value = this.getAttribute('kind');
    return value !== null && KINDS.includes(value) ? (value as RecordingKind) : null;
  }

  set kind(value: RecordingKind | null) {
    if (value === null) this.removeAttribute('kind');
    else this.setAttribute('kind', String(value));
  }

  /** Where @salsa/client's `dist/` files are served, as the session elements' `assets`. */
  get assets(): string {
    return this.getAttribute('assets') ?? '';
  }

  set assets(value: string) {
    this.setAttribute('assets', String(value));
  }

  /** A desktop's recording's zoom: the attribute `zoom`, `fit` (the default: scaled down to fit
   * the element's box whole, never up) or `100%` (one CSS pixel a desktop pixel, scrolling in the
   * box). Live; a terminal's or an agent's recording is drawn as it is. */
  get zoom(): DesktopZoom {
    return this.getAttribute('zoom') === '100%' ? '100%' : 'fit';
  }

  set zoom(value: DesktopZoom) {
    this.setAttribute('zoom', String(value));
  }

  /** The host's recording source: asked for the recording's bytes. */
  get source(): RecordingSource | null {
    return this.#source;
  }

  set source(value: RecordingSource | null) {
    callable(value, 'source');
    this.#source = value;
  }

  /** 1, 2, 4, 8 or 16 (any other is a `RangeError`); kept for the next `load()`. */
  get speed(): PlayerSpeed {
    return this.#speed;
  }

  set speed(value: PlayerSpeed) {
    if (!SPEEDS.includes(value)) throw new RangeError(`speed is 1, 2, 4, 8 or 16, not ${String(value)}`);
    this.#speed = value;
    if (this.#player !== null) this.#player.speed = value;
  }

  get state(): PlayerState {
    return this.#player?.state ?? 'idle';
  }

  get error(): ErrorDetail | null {
    return this.#player?.error ?? null;
  }

  /** ms */
  get position(): number {
    return this.#player?.position ?? 0;
  }

  /** ms */
  get duration(): number {
    return this.#player?.duration ?? 0;
  }

  get timeline(): readonly TimelineEntry[] {
    return this.#player?.timeline ?? [];
  }

  get truncated(): boolean {
    return this.#player?.truncated ?? false;
  }

  /** A desktop's frames drawn since `load()`. */
  get presented(): number {
    return this.#player?.presented ?? 0;
  }

  /** The library's player, null before `load()`. */
  get player(): RecordingPlayer | null {
    return this.#player;
  }

  /** Makes a player for `recording` of `kind` from `source` and reads it: `ready` at 0, or
   * `error`. A `TypeError` without one of them. A new `load()` disposes the last player. */
  load(): Promise<void> {
    const recording = this.recording;
    const kind = this.kind;
    const source = this.#source;
    if (recording === '' || kind === null || source === null) {
      return Promise.reject(new TypeError('<salsa-player> needs recording, kind and source to load'));
    }
    this.close();
    const assets = this.assets;
    const theme = kind === 'desktop' ? {} : { theme: terminalTheme(this) };
    const player = new RecordingPlayer(this.#box, { recording, kind, source, zoom: this.zoom, ...theme, ...(assets === '' ? {} : { assets }) });
    for (const name of ['state', 'time', 'timeline'] as const) {
      player.addEventListener(name, (e: Event) => {
        if (this.#player !== player) return;
        this.dispatchEvent(new CustomEvent(`salsa-player-${name}`, { detail: (e as CustomEvent).detail as unknown, bubbles: true, composed: true }));
      });
    }
    player.speed = this.#speed;
    this.#player = player;
    this.#themed = kind !== 'desktop';
    return player.load();
  }

  play(): void {
    this.#player?.play();
  }

  pause(): void {
    this.#player?.pause();
  }

  seek(ms: number): void {
    this.#player?.seek(ms);
  }

  /** A terminal's or an agent's visible lines; null for a desktop, or before `load()`. */
  screenText(): readonly string[] | null {
    return this.#player?.screenText() ?? null;
  }

  /** Disposes the player. */
  close(): void {
    const player = this.#player;
    this.#player = null;
    player?.dispose();
  }

  readonly #refresh = (): void => this.refreshTheme();

  /** Reads the `--salsa-terminal-*` colours again, and draws a terminal's or an agent's recording
   * in them from now on, as `<salsa-terminal>`'s `refreshTheme()`. A desktop's takes none. */
  refreshTheme(): void {
    const player = this.#player;
    if (player !== null && this.#themed) player.setTheme(terminalTheme(this));
  }

  /** @internal */
  connectedCallback(): void {
    colorScheme().addEventListener('change', this.#refresh);
  }

  /** @internal `hidden` pauses a playing player; `zoom` is the player's at once. */
  attributeChangedCallback(name: string): void {
    if (name === 'hidden' && this.hidden) this.#player?.pause();
    if (name === 'zoom' && this.#player !== null) this.#player.zoom = this.zoom;
  }

  /** @internal Removing the element disposes its player. */
  disconnectedCallback(): void {
    colorScheme().removeEventListener('change', this.#refresh);
    this.close();
  }
}

/** `addEventListener` typed by SalsaPlayerElementEventMap (a declaration alone: the element's is HTMLElement's). */
export interface SalsaPlayerElement {
  addEventListener<K extends keyof SalsaPlayerElementEventMap>(type: K, listener: (this: SalsaPlayerElement, ev: SalsaPlayerElementEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
  addEventListener<K extends keyof HTMLElementEventMap>(type: K, listener: (this: SalsaPlayerElement, ev: HTMLElementEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
  addEventListener(type: string, listener: EventListenerOrEventListenerObject, options?: boolean | AddEventListenerOptions): void;
}

declare global {
  interface HTMLElementTagNameMap {
    'salsa-terminal': SalsaTerminalElement;
    'salsa-desktop': SalsaDesktopElement;
    'salsa-player': SalsaPlayerElement;
    'salsa-agent': SalsaAgentElement;
  }
}

// Importing the package defines the seven tags (the three of lists.ts by its import), skipping one
// that is already defined.
if (customElements.get('salsa-agent') === undefined) customElements.define('salsa-agent', SalsaAgentElement);
if (customElements.get('salsa-terminal') === undefined) customElements.define('salsa-terminal', SalsaTerminalElement);
if (customElements.get('salsa-desktop') === undefined) customElements.define('salsa-desktop', SalsaDesktopElement);
if (customElements.get('salsa-player') === undefined) customElements.define('salsa-player', SalsaPlayerElement);
