// The public API of @salsa/elements 0.2.0: tsc's declarations of src/index.ts and every module they reach.

// src/index.d.ts
import { type ClipboardDetail, type ClipboardFormats, type DesktopDetails, type DesktopEgress, type DesktopSize, DesktopSession, type DesktopZoom, type ErrorDetail, type FileMove, FileMoves, type FilesAccess, type FilesCopied, type FileSource, type GapDetail, type KeyboardLayoutSetting, type LeaseDetail, type NoticeDetail, type PlayerSpeed, type PlayerState, type PlayerStateDetail, type PlayerTimeDetail, type PlayerTimelineDetail, type PromptDetail, type ReadyDetail, type RecordingKind, RecordingPlayer, type RecordingSource, type StatusDetail, type TerminalGap, type TerminalSize, TerminalSession, type TicketSource, type TimelineEntry, type Transport, type WatchersDetail } from '@salsa/client';
export * from './lists.ts';
import { SalsaAgentElement } from './agent.ts';
import { type FileTransfer, type TransferDetail } from './files.ts';
export { type FileTransfer, MAX_FILE_BYTES, MAX_TRANSFERS, type TransferDetail, type TransferState } from './files.ts';
export { AGENT_MESSAGES, type AgentEvent, type AgentEvents, type AgentMessages, type AgentProvider, type AgentRun, type AgentSource, type AgentMoment, type AgentWatch, RUN_ENDED, SalsaAgentElement, type SalsaAgentElementEventMap, agentWatch, } from './agent.ts';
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
/** Salsa's design tokens, which the elements with text and controls of their own read
 * (`<salsa-targets>`, `<salsa-recordings>`, `<salsa-confirmations>`, `<salsa-agent>`); their text
 * takes the page's own font and colour: `PROPERTIES.tokens`. */
declare const TOKENS: {
    readonly bg: '--salsa-color-bg';
    readonly surface: '--salsa-color-surface';
    /** A field's background: when unset, `bg`. */
    readonly sunken: '--salsa-color-sunken';
    readonly text: '--salsa-color-text';
    readonly textMuted: '--salsa-color-text-muted';
    readonly border: '--salsa-color-border';
    /** The lines between rows and around cards: when unset, `border`. */
    readonly borderSubtle: '--salsa-color-border-subtle';
    readonly accent: '--salsa-color-accent';
    readonly accentText: '--salsa-color-accent-text';
    /** Behind the person's own words in `<salsa-agent>`'s conversation. */
    readonly accentSubtle: '--salsa-color-accent-subtle';
    readonly danger: '--salsa-color-danger';
    /** The words on `danger`: `<salsa-agent>`'s Stop. */
    readonly dangerText: '--salsa-color-danger-text';
    /** The status colours of `<salsa-agent>`: each a state's pill's words, on its `Subtle`. */
    readonly dangerSubtle: '--salsa-color-danger-subtle';
    readonly success: '--salsa-color-success';
    readonly successSubtle: '--salsa-color-success-subtle';
    readonly warning: '--salsa-color-warning';
    readonly warningSubtle: '--salsa-color-warning-subtle';
    readonly info: '--salsa-color-info';
    readonly infoSubtle: '--salsa-color-info-subtle';
    readonly focus: '--salsa-color-focus';
    readonly fontFamilyMono: '--salsa-font-family-mono';
    readonly fontSize1: '--salsa-font-size-1';
    readonly space1: '--salsa-space-1';
    readonly space2: '--salsa-space-2';
    readonly space3: '--salsa-space-3';
    readonly space4: '--salsa-space-4';
    readonly radius: '--salsa-radius';
    /** A message's and a card's corners in `<salsa-agent>`. */
    readonly radiusLg: '--salsa-radius-lg';
};
/**
 * Every custom property an element reads, and what it is: the embedder's guide lists the same
 * (`checks/embed/theme.py`). Each name is written out in full here, where the check finds it.
 */
export declare const PROPERTIES: {
    /** The box around the picture, in each element. */
    readonly background: '--salsa-background';
    /** An agent's marks over a watched desktop: their outline and badge. */
    readonly agentMark: '--salsa-agent-mark';
    /** The room between a terminal's text and its element's edges, on every side, in the terminal's
     * background (a player's, in the box's): a CSS length, 0 unless the host sets it. The terminal's
     * columns and rows fit the space inside it. */
    readonly terminalPadding: '--salsa-terminal-padding';
    /** A terminal's colours (`TerminalTheme`), by its names. */
    readonly terminal: {
        readonly foreground: '--salsa-terminal-foreground';
        readonly background: '--salsa-terminal-background';
        readonly cursor: '--salsa-terminal-cursor';
        readonly black: '--salsa-terminal-black';
        readonly red: '--salsa-terminal-red';
        readonly green: '--salsa-terminal-green';
        readonly yellow: '--salsa-terminal-yellow';
        readonly blue: '--salsa-terminal-blue';
        readonly magenta: '--salsa-terminal-magenta';
        readonly cyan: '--salsa-terminal-cyan';
        readonly white: '--salsa-terminal-white';
        readonly brightBlack: '--salsa-terminal-bright-black';
        readonly brightRed: '--salsa-terminal-bright-red';
        readonly brightGreen: '--salsa-terminal-bright-green';
        readonly brightYellow: '--salsa-terminal-bright-yellow';
        readonly brightBlue: '--salsa-terminal-bright-blue';
        readonly brightMagenta: '--salsa-terminal-bright-magenta';
        readonly brightCyan: '--salsa-terminal-bright-cyan';
        readonly brightWhite: '--salsa-terminal-bright-white';
    };
    /** Salsa's design tokens (`TOKENS`, above): a table for a host page's own code, which the
     * elements never read. A build that defines `__SALSA_ELEMENTS_HOST__` false (Salsa's app's,
     * whose pages read none of it) leaves it out. */
    readonly tokens: typeof TOKENS;
};
/** What both elements share: the attributes, the ticket source, the session and its events. */
declare abstract class SalsaElement extends HTMLElement {
    #private;
    static get observedAttributes(): string[];
    /**
     * The escape chord: the attribute `escape-chord`, by `@salsa/client`'s grammar (two or
     * more of Ctrl, Alt, Shift and Meta, in that order, then one key by its `KeyboardEvent.code`),
     * which its `parseEscapeChord` checks here before a session reads it. Default
     * `Ctrl+Alt+Shift+Enter`. A bad attribute value reads as the default, with one console warning;
     * setting a bad value is the library's `RangeError`, even before a session exists. Live.
     */
    get escapeChord(): string;
    set escapeChord(value: string);
    /**
     * How the page reaches its sessions' files: `@salsa/client`'s `fileGrantAccess`, with a file grant
     * the host's backend asks for (`embed_files`). Null (the default) moves none through `fileMoves`.
     */
    fileAccess: FilesAccess | null;
    /**
     * The open session's files (`FileMoves`): uploads and downloads of any size, by every way its
     * target has, and the target's folders. Null without an open session or a `fileAccess`. It is the
     * session's: another is made for the next. `salsa-files` says each change of its `list` and of
     * its `copied`.
     */
    get fileMoves(): FileMoves | null;
    /** Whether files dropped on the element are uploaded (`fileMoves.drop`): the boolean attribute
     * `file-drop`. */
    get fileDrop(): boolean;
    set fileDrop(on: boolean);
    /** Who is attached to the session, or null. */
    get watchers(): WatchersDetail | null;
    /** A watched agent session's lease, or null. */
    get lease(): LeaseDetail | null;
    /** The target `connect()` opens. */
    get target(): string;
    set target(value: string);
    /** Where @salsa/client's `dist/` files are served, on the page's origin; empty is the
     * package's default (the directory of `salsa-client.js`). */
    get assets(): string;
    set assets(value: string);
    /** `auto` (the default), `webtransport` or `wss`; any other value reads as `auto`. */
    get transport(): Transport;
    set transport(value: Transport);
    /** The host's ticket source: asked for a ticket for each attachment. */
    get tickets(): TicketSource | null;
    set tickets(value: TicketSource | null);
    /** The session's status, `idle` before the first `connect()`. */
    get status(): StatusDetail;
    /** Makes a session in the shadow root and opens `target`. A `TypeError` without `tickets` or
     * `target`; an `InvalidStateError` while one is connecting or open. */
    connect(): void;
    /** As `connect()`, but joins the session `session`: a `TypeError` without `tickets`,
     * an `InvalidStateError` while one is connecting or open. */
    join(session: string): void;
    /** Answers a `salsa-prompt` round. */
    answer(round: number, answers: readonly string[]): void;
    /** Pastes `text` into the session, as the library's `paste`. */
    paste(text: string): void;
    /** Closes the session. */
    close(): void;
    /** Sends one chord (`Ctrl+Alt+Delete`, `Meta`, `Ctrl+C`), as the library's `sendKeys`. */
    sendKeys(chord: string): void;
    /** The element itself, full screen, with the keyboard locked where the browser allows it. */
    fullscreen(): Promise<void>;
}
/** `<salsa-terminal>`: a terminal session. */
export declare class SalsaTerminalElement extends SalsaElement {
    #private;
    constructor();
    /** The library's session, while there is one. */
    get session(): TerminalSession | null;
    /** Reads the `--salsa-terminal-*` colours again, and gives them to the open terminal: a host
     * calls it after it changes its theme (a class on its root, say). A change of the person's
     * colour scheme calls it by itself. Without a session it does nothing: the next `connect()` or
     * `join()` reads them. */
    refreshTheme(): void;
    /**
     * The host's file source (embed-terminal-files): what moves the files `upload()` and
     * `download()` ask for. `@salsa/client`'s `fileGrantSource` moves them with Salsa itself, with a
     * file grant the host's backend asks for (`embed_files`). Null (the default) moves none.
     */
    get files(): FileSource | null;
    set files(value: FileSource | null);
    /**
     * Uploads `file` to `path` on the session's target (a path that isn't absolute is in the
     * account's home folder; a file there is replaced), through `files`. `salsa-transfer` says it
     * at each change, as the returned transfer's `ended` does at its end. At most 4 go at once, the
     * rest wait. The file goes as one request, which a broken connection ends: `fileMoves` sends
     * parts and goes on by itself. A `TypeError` without `files`, a `file` or a `path`; an
     * `InvalidStateError` without an open session.
     */
    upload(file: Blob, path: string): FileTransfer;
    /**
     * Downloads `path` on the session's target through `files`: once done, its `salsa-transfer`
     * (and `ended`) has the file's bytes as `file`, for the host to save: it is held in the page's
     * memory, which `fileMoves.download()` never does. As `upload()`, otherwise.
     */
    download(path: string): FileTransfer;
    /** Gives the keyboard to the terminal. Before its terminal is made (a `focus()` just after
     * `connect()`), nothing in the shadow root takes it: the session does when the terminal is made,
     * unless the focus has moved meanwhile. */
    focus(options?: FocusOptions): void;
    /** The terminal's columns and rows, once it has a geometry. */
    get size(): TerminalSize | null;
    /** Screen-reader mode: the boolean attribute `screen-reader`. Live. */
    get screenReader(): boolean;
    set screenReader(on: boolean);
    /** The gaps the session received, oldest first: the lines its skipped-lines markers stand for. */
    get gaps(): readonly TerminalGap[];
    /** Brings the marker of `gaps[index]` into view: the middle of its line in client coordinates,
     * or null when the marker isn't in the terminal's buffer. */
    revealGap(index: number): {
        readonly x: number;
        readonly y: number;
    } | null;
}
/** `addEventListener` typed by SalsaTerminalElementEventMap (a declaration alone: the element's is HTMLElement's). */
export interface SalsaTerminalElement {
    addEventListener<K extends keyof SalsaTerminalElementEventMap>(type: K, listener: (this: SalsaTerminalElement, ev: SalsaTerminalElementEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
    addEventListener<K extends keyof HTMLElementEventMap>(type: K, listener: (this: SalsaTerminalElement, ev: HTMLElementEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
    addEventListener(type: string, listener: EventListenerOrEventListenerObject, options?: boolean | AddEventListenerOptions): void;
}
/** `<salsa-desktop>`: a desktop session (vnc; an rdp target's element has `protocol="rdp"`). */
export declare class SalsaDesktopElement extends SalsaElement {
    #private;
    static get observedAttributes(): string[];
    constructor();
    /** `vnc` (the default) or `rdp`: an rdp desktop asks for the element's size, and follows it. */
    get protocol(): 'vnc' | 'rdp';
    set protocol(value: 'vnc' | 'rdp');
    /** The library's session, while there is one. */
    get session(): DesktopSession | null;
    /** Gives the keyboard to the desktop: to its keyboard input, past an agent's marks' X's, which
     * come before it in the shadow root for Tab (delegatesFocus would pick the first of them). */
    focus(options?: FocusOptions): void;
    /** The element full screen, as `fullscreen()`, where a click on the desktop then locks the
     * pointer to it: the library's `fullscreen(element, {pointerLock: true})`. */
    lockPointer(): Promise<void>;
    /** Pastes a clipboard's formats into the desktop, as the library's `pasteFormats`: its text,
     * and its HTML and PNG (the rich clipboard). */
    pasteFormats(formats: ClipboardFormats): void;
    /** The desktop's size in desktop pixels, once it has presented. */
    get size(): DesktopSize | null;
    /** The egress the desktop asks for: the attribute `egress`, `auto` (the
     * default: the library chooses; another value reads as it), `v`, `rects` (lossless),
     * `passthrough`, or `stills` (for a join). Read at the next `connect()` or `join()`. */
    get egress(): DesktopEgress;
    set egress(value: DesktopEgress);
    /** The keyboard layout an rdp desktop opens with: the attribute `keyboard-layout`,
     * `auto` (the default; another value reads as it), `translated` or a layout id. Read at the next
     * `connect()`. */
    get keyboardLayout(): KeyboardLayoutSetting;
    set keyboardLayout(value: KeyboardLayoutSetting);
    /** Whether Cmd acts as Ctrl: the attribute `cmd-ctrl`, `auto` (the default: on for an
     * Apple platform; another value reads as it), `on` or `off`. Live. */
    get cmdCtrl(): 'auto' | 'on' | 'off';
    set cmdCtrl(value: 'auto' | 'on' | 'off');
    /** Whether the sound is muted: the boolean attribute `muted`. Live. */
    get muted(): boolean;
    set muted(on: boolean);
    /** The desktop's zoom: the attribute `zoom`, `fit` (the default: a desktop
     * larger than the element is scaled down to fit it; another value reads as it) or `100%`
     * (it scrolls in the element). Live. */
    get zoom(): DesktopZoom;
    set zoom(value: DesktopZoom);
    /** Follow along: the boolean attribute `follow-along`, as the
     * library's `followAlong`: a watched agent's pointer actions show their target first, and go
     * 600 ms later. Live. */
    get followAlong(): boolean;
    set followAlong(on: boolean);
    /** The desktop's egress, display, keyboard and sound, or null without a session. */
    get details(): DesktopDetails | null;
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
/**
 * `<salsa-player>`: a recording, played from the host's `source`. Headless:
 * it draws the recording (`::part(screen)`), a desktop's pointer (`::part(pointer)`) and the fields
 * an agent's `type_secret` typed into, greyed (`::part(blanks)`), and has no control and no text;
 * the host draws its own from the element's state, position, duration and timeline and its events.
 * `hidden` pauses a playing player; removing the element disposes it. A desktop's recording shows
 * at `zoom`: fitted to the element's box by default, or at 100%.
 */
export declare class SalsaPlayerElement extends HTMLElement {
    #private;
    static get observedAttributes(): string[];
    constructor();
    /** The recording's id: the attribute `recording`, `''` until set. */
    get recording(): string;
    set recording(value: string);
    /** The attribute `kind`: `terminal`, `agent` or `desktop`; null for anything else. */
    get kind(): RecordingKind | null;
    set kind(value: RecordingKind | null);
    /** Where @salsa/client's `dist/` files are served, as the session elements' `assets`. */
    get assets(): string;
    set assets(value: string);
    /** A desktop's recording's zoom: the attribute `zoom`, `fit` (the default: scaled down to fit
     * the element's box whole, never up) or `100%` (one CSS pixel a desktop pixel, scrolling in the
     * box). Live; a terminal's or an agent's recording is drawn as it is. */
    get zoom(): DesktopZoom;
    set zoom(value: DesktopZoom);
    /** The host's recording source: asked for the recording's bytes. */
    get source(): RecordingSource | null;
    set source(value: RecordingSource | null);
    /** 1, 2, 4, 8 or 16 (any other is a `RangeError`); kept for the next `load()`. */
    get speed(): PlayerSpeed;
    set speed(value: PlayerSpeed);
    get state(): PlayerState;
    get error(): ErrorDetail | null;
    /** ms */
    get position(): number;
    /** ms */
    get duration(): number;
    get timeline(): readonly TimelineEntry[];
    get truncated(): boolean;
    /** A desktop's frames drawn since `load()`. */
    get presented(): number;
    /** The library's player, null before `load()`. */
    get player(): RecordingPlayer | null;
    /** Makes a player for `recording` of `kind` from `source` and reads it: `ready` at 0, or
     * `error`. A `TypeError` without one of them. A new `load()` disposes the last player. */
    load(): Promise<void>;
    play(): void;
    pause(): void;
    seek(ms: number): void;
    /** A terminal's or an agent's visible lines; null for a desktop, or before `load()`. */
    screenText(): readonly string[] | null;
    /** Disposes the player. */
    close(): void;
    /** Reads the `--salsa-terminal-*` colours again, and draws a terminal's or an agent's recording
     * in them from now on, as `<salsa-terminal>`'s `refreshTheme()`. A desktop's takes none. */
    refreshTheme(): void;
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

// src/lists.d.ts
import { SalsaRecordingsElement } from './recordings.ts';
import { SalsaTargetsElement } from './targets.ts';
import { SalsaConfirmationsElement } from './confirmations.ts';
export { CONFIRMATIONS_MESSAGES, type ConfirmationDecide, type ConfirmationItem, type ConfirmationKind, type ConfirmationOpen, type ConfirmationSource, type ConfirmationsMessages, type Decision, SalsaConfirmationsElement, type SalsaConfirmationsElementEventMap, } from './confirmations.ts';
export { RECORDINGS_MESSAGES, type RecordingItem, type RecordingListSource, type RecordingPage, type RecordingsMessages, SalsaRecordingsElement, type SalsaRecordingsElementEventMap, durationText, } from './recordings.ts';
export { SalsaTargetsElement, type SalsaTargetsElementEventMap, TARGETS_MESSAGES, type TargetItem, type TargetPage, type TargetQuery, type TargetSource, type TargetsMessages, } from './targets.ts';
declare global {
    interface HTMLElementTagNameMap {
        'salsa-targets': SalsaTargetsElement;
        'salsa-recordings': SalsaRecordingsElement;
        'salsa-confirmations': SalsaConfirmationsElement;
    }
}

// src/recordings.d.ts
/** A recording, as the API's `recording_list` gives it (the members the list shows). */
export interface RecordingItem {
    /** Its id, which `<salsa-player>`'s `recording` takes. */
    readonly id: string;
    /** `terminal`, `agent` or `desktop`: `<salsa-player>`'s `kind`. */
    readonly kind: 'terminal' | 'agent' | 'desktop';
    readonly target: string;
    /** Who recorded it, in words; the column is left out when no item has it. */
    readonly who?: string;
    /** Who recorded it, by id. */
    readonly principal?: string;
    /** When it started (RFC 3339). */
    readonly started_at: string;
    readonly duration_ms: number;
    /** `live`, `complete`, `incomplete` or `missing`. */
    readonly state: string;
}
export interface RecordingPage {
    readonly items: readonly RecordingItem[];
    readonly next_cursor: string | null;
}
/** The host's source of recordings: its backend's `recording_list`, with the host's own filters.
 * `cursor` is null for the first page. */
export type RecordingListSource = (query: {
    readonly cursor: string | null;
}, signal: AbortSignal) => Promise<RecordingPage>;
/** `<salsa-recordings>`'s words. */
export interface RecordingsMessages {
    /** The table's caption. */
    readonly caption: string;
    readonly started: string;
    readonly target: string;
    readonly who: string;
    readonly kind: string;
    readonly length: string;
    readonly state: string;
    readonly kindName: (kind: string) => string;
    readonly stateName: (state: string) => string;
    /** When a recording started, as a person reads it. */
    readonly when: (iso: string) => string;
    /** A length in ms, as a person reads it. */
    readonly duration: (ms: number) => string;
    readonly count: (count: number) => string;
    readonly empty: string;
    readonly more: string;
    readonly loading: string;
    readonly retry: string;
}
/** `M:SS`, or `H:MM:SS` from an hour. */
export declare function durationText(ms: number): string;
export declare const RECORDINGS_MESSAGES: RecordingsMessages;
export interface SalsaRecordingsElementEventMap {
    /** A recording was activated. Cancelable: `preventDefault()` keeps a link from being followed
     * and the `player` from playing it. */
    'salsa-open': CustomEvent<{
        readonly recording: RecordingItem;
    }>;
}
/**
 * `<salsa-recordings>`: the recordings from `source`. Attributes: `player` (the id of a
 * `<salsa-player>` in the element's document, which plays a recording opened). Properties: `source`,
 * `link`, `whoLink` (who recorded it, as a link) and `messages`.
 */
export declare class SalsaRecordingsElement extends HTMLElement {
    #private;
    constructor();
    /** The host's source; setting it lists the recordings (once the element is in a document). */
    get source(): RecordingListSource | null;
    set source(value: RecordingListSource | null);
    /** A recording's link: with it, each recording's time is a link; without it, a button. */
    get link(): ((recording: RecordingItem) => string) | null;
    set link(value: ((recording: RecordingItem) => string) | null);
    /** Who recorded it, as a link (to that principal's recordings, say); without it, text. */
    get whoLink(): ((recording: RecordingItem) => string) | null;
    set whoLink(value: ((recording: RecordingItem) => string) | null);
    /** The id of the `<salsa-player>` that plays a recording opened: the attribute `player`. */
    get player(): string;
    set player(value: string);
    get messages(): RecordingsMessages;
    set messages(value: Partial<RecordingsMessages>);
    get items(): readonly RecordingItem[];
    get state(): 'idle' | 'loading' | 'error' | 'ready';
    /** Lists the recordings again, from the first page. */
    refresh(): void;
}

// src/targets.d.ts
/** A target, as the API's `target_list` gives it. */
export interface TargetItem {
    /** Its name. */
    readonly name: string;
    /** `ssh`, a terminal; `vnc` or `rdp`, a desktop. */
    readonly kind: string;
    /** Its host, shown after its kind in muted text; none (absent or null) for one with no address. */
    readonly host?: string | null;
}
/** A page of targets, as `target_list` answers. */
export interface TargetPage {
    readonly items: readonly TargetItem[];
    /** The cursor of the next page, or null on the last. */
    readonly next_cursor: string | null;
}
/** What `<salsa-targets>` asks its source: the search (`''` for all) and the page's cursor (null for
 * the first). */
export interface TargetQuery {
    readonly q: string;
    readonly cursor: string | null;
}
/** The host's source of targets: its backend's `target_list`. A rejection is shown as its message,
 * with Retry. `signal` aborts an ask the element no longer needs. */
export type TargetSource = (query: TargetQuery, signal: AbortSignal) => Promise<TargetPage>;
/** `<salsa-targets>`'s words. */
export interface TargetsMessages {
    /** The search field's label. */
    readonly search: string;
    /** The list's accessible name. */
    readonly list: string;
    /** The live region's words for `count` targets shown. */
    readonly count: (count: number) => string;
    /** No target at all. */
    readonly empty: string;
    /** No target matches the search `q`. */
    readonly noneMatch: (q: string) => string;
    readonly more: string;
    readonly loading: string;
    readonly retry: string;
    /** A target's kind, in words. */
    readonly kind: (kind: string) => string;
    /** The word on each target that says a press opens it. */
    readonly open: string;
    /** Give a task's words (with `tasks`). */
    readonly task: string;
    /** Give a task's accessible name, for the target `name`. */
    readonly taskLabel: (name: string) => string;
}
export declare const TARGETS_MESSAGES: TargetsMessages;
/** `<salsa-targets>`'s events. */
export interface SalsaTargetsElementEventMap {
    /** A target was activated. Cancelable: `preventDefault()` keeps a link from being followed. */
    'salsa-open': CustomEvent<{
        readonly target: TargetItem;
    }>;
    /** The person changed the search (each change): a host may keep it in its URL. */
    'salsa-search': CustomEvent<{
        readonly q: string;
    }>;
    /** A target's Give a task was pressed (with `tasks`): the host gives the target to its task box. */
    'salsa-task': CustomEvent<{
        readonly target: TargetItem;
    }>;
}
/**
 * `<salsa-targets>`: the targets from `source`, searched. Attributes: `q` (the search; setting it
 * lists again), `no-search` (no search field) and `tasks` (each target has Give a task: the
 * `salsa-task` event). Properties: `source`, `link` and `messages`.
 * Slots: `above` (between the search and the list) and `heading` (the list's heading, beside its
 * count). Focusing the element focuses its search.
 */
export declare class SalsaTargetsElement extends HTMLElement {
    #private;
    static get observedAttributes(): string[];
    constructor();
    /** The search: the attribute `q`, `''` by default. */
    get q(): string;
    set q(value: string);
    /** The host's source of targets; setting it lists them (once the element is in a document). */
    get source(): TargetSource | null;
    set source(value: TargetSource | null);
    /** A target's link: with it, each target is a link to `link(target)`; without it (null), a button. */
    get link(): ((target: TargetItem) => string) | null;
    set link(value: ((target: TargetItem) => string) | null);
    /** Its words: set some or all of them; the rest stay the defaults (`TARGETS_MESSAGES`). */
    get messages(): TargetsMessages;
    set messages(value: Partial<TargetsMessages>);
    /** The targets shown. */
    get items(): readonly TargetItem[];
    /** `loading`, `error` or `ready` (`idle` before the first list). */
    get state(): 'idle' | 'loading' | 'error' | 'ready';
    /** Lists the targets again, from the first page, for the search `q`. */
    refresh(): void;
}

// src/confirmations.d.ts
/** What waits: an action held for a decision (the default), a run that asks and waits for the
 * person's reply (its state `asking`), or a run that sleeps in a wait for a change (`sleeping`). */
export type ConfirmationKind = 'confirmation' | 'asking' | 'sleeping';
/** A held action waiting for a decision, or a run waiting for the person's words. */
export interface ConfirmationItem {
    /** Its id: the one `decide` is given (an approval's `ap-…`, say); a run's (`ru-…`) for a run. */
    readonly id: string;
    /** What it is: `confirmation` when left out, with Confirm and Decline; `asking` or `sleeping`, a
     * run, with the button that calls the host's `open`. */
    readonly kind?: ConfirmationKind;
    /** What is held, in words (the run's `confirmation` event's text, say); for a run that asks,
     * what its model said (its `answer`), and for one that sleeps, what it waits for (its `wait`'s
     * `what`). */
    readonly what: string;
    /** The task of the run it is of, which tells two runs on one target apart. */
    readonly task?: string | null;
    /** The target it acts on. */
    readonly target?: string;
    /** Its detail (a command, a path), shown as it is, one line per line. */
    readonly detail?: string | null;
    /** The words above aren't all of what is held (the `cut` of the run's `confirmation` event and of
     * `confirmation.pending`): it can be declined, not confirmed. A backend reads the rest with
     * `run_confirmation`, and gives it as `detail` without `cut`. */
    readonly cut?: boolean;
    /** When it expires (RFC 3339), if it does; for a run that sleeps, when its wait runs out (its
     * `wait`'s `until`). */
    readonly expires_at?: string | null;
}
export type Decision = 'confirm' | 'decline';
/** The host's source: what waits now. */
export type ConfirmationSource = (signal: AbortSignal) => Promise<{
    readonly items: readonly ConfirmationItem[];
}>;
/** The host's decision: its backend's `run_decide`. A rejection is shown on the item. */
export type ConfirmationDecide = (confirmation: ConfirmationItem, decision: Decision) => Promise<unknown>;
/** The host's action on a run that waits (`asking` or `sleeping`): it shows the run where the person
 * replies or wakes it (its `<salsa-agent>`, say). A rejection or a throw is shown on the item. */
export type ConfirmationOpen = (item: ConfirmationItem) => unknown;
export interface ConfirmationsMessages {
    /** The list's accessible name. */
    readonly list: string;
    readonly count: (count: number) => string;
    readonly empty: string;
    readonly confirm: string;
    readonly decline: string;
    /** Said in place of Confirm on an item that is `cut`. */
    readonly cut: string;
    /** What a run that asks is, over its words. */
    readonly asking: string;
    /** What a run that sleeps is, over its words. */
    readonly sleeping: string;
    /** The button that opens a run that asks. */
    readonly reply: string;
    /** The button that opens a run that sleeps. */
    readonly open: string;
    /** The task line of the run an item is of. */
    readonly task: (task: string) => string;
    /** The target line. */
    readonly target: (target: string) => string;
    /** When it expires, as a person reads it. */
    readonly expires: (iso: string) => string;
    /** When a sleeping run's wait runs out, as a person reads it. */
    readonly until: (iso: string) => string;
    readonly loading: string;
    readonly retry: string;
}
export declare const CONFIRMATIONS_MESSAGES: ConfirmationsMessages;
export interface SalsaConfirmationsElementEventMap {
    /** A decision the host's `decide` took. */
    'salsa-decided': CustomEvent<{
        readonly confirmation: ConfirmationItem;
        readonly decision: Decision;
    }>;
}
/**
 * `<salsa-confirmations>`: what waits, from `source`, decided by `decide`; a run that waits for the
 * person's words opened by `open`. Attribute: `interval` (seconds between reads; none by default).
 * Properties: `source`, `decide`, `open`, `messages`.
 */
export declare class SalsaConfirmationsElement extends HTMLElement {
    #private;
    static get observedAttributes(): string[];
    constructor();
    get source(): ConfirmationSource | null;
    set source(value: ConfirmationSource | null);
    get decide(): ConfirmationDecide | null;
    set decide(value: ConfirmationDecide | null);
    /** The host's action on a run that waits (`asking` or `sleeping`); with none, its button is
     * disabled. */
    get open(): ConfirmationOpen | null;
    set open(value: ConfirmationOpen | null);
    /** Seconds between reads of the source: the attribute `interval`; 0 (the default) reads only at
     * `refresh()` and after a decision. */
    get interval(): number;
    set interval(value: number);
    get messages(): ConfirmationsMessages;
    set messages(value: Partial<ConfirmationsMessages>);
    /** What waits, as last read. */
    get items(): readonly ConfirmationItem[];
    get state(): 'idle' | 'loading' | 'error' | 'ready';
    /** Reads the source again. */
    refresh(): void;
}

// src/agent.d.ts
import { type MicrophoneWords } from '@salsa/client';
import { type AgentEvent, type AgentRun, type AgentSkill, type AgentWatch } from './agent-model.ts';
export { type AgentEvent, type AgentRun, type AgentSkill, type AgentWatch, RUN_ENDED, agentWatch } from './agent-model.ts';
/** A read of a run's events, as the API's `run_events` answers. */
export interface AgentEvents {
    readonly run: AgentRun;
    readonly events: readonly AgentEvent[];
    /** The `after` of the next read. */
    readonly after: number;
}
/** A step's time, as its link says it, and the link: where the host shows that moment. */
export interface AgentMoment {
    readonly time: string;
    readonly href: string;
}
export interface AgentProvider {
    readonly name: string;
    readonly model: string;
}
/**
 * The host's agent source: its backend's run operations. A rejection's `message` is shown; one
 * whose `retryable` is true, from `events`, is tried again; one from `start` whose `field` is
 * `task`, `provider` or `skill` is shown on that field, and one with `inputs` (an object: a
 * skill's inputs that are wrong, by name, and what is wrong with each) on those inputs. The panel
 * offers what `message`, `wake`, `lease` and `skills` do only when the source has them.
 */
export interface AgentSource {
    /** The providers the person may use (`provider_list`), and whether they may say a task or a
     * message aloud (`speech`). */
    providers(signal: AbortSignal): Promise<{
        readonly items: readonly AgentProvider[];
        readonly speech?: boolean;
    }>;
    /** Starts a run (`run_create`): from `skill` with its `inputs` filled in when the person chose
     * one, the `task` then their words added to it (`''` for none). */
    start(request: {
        readonly task: string;
        readonly target: string;
        readonly provider?: string;
        readonly skill?: string;
        readonly inputs?: Readonly<Record<string, string>>;
    }): Promise<AgentRun>;
    /** The run's events after `after` (null: from the first), waiting for one a while (`run_events`). */
    events(run: string, after: number | null, signal: AbortSignal): Promise<AgentEvents>;
    /** Stops the run (`run_stop`). */
    stop(run: string): Promise<unknown>;
    /** Decides its held action (`run_decide`). */
    decide(run: string, approval: string, decision: 'confirm' | 'decline'): Promise<unknown>;
    /** All that a held action does, in words (`run_confirmation`'s `text`), asked for when its event is
     * `cut`: with it the card shows the whole and has Confirm. */
    confirmation?(run: string, approval: string): Promise<string>;
    /** Sends the person's words to the run (`run_message`): with it, the panel has its message box. */
    message?(run: string, text: string): Promise<unknown>;
    /** Holds anew the action nobody confirmed in time (`run_ask_again`): with it, the card of a
     * run's `lapsed` has Ask again. */
    askAgain?(run: string): Promise<unknown>;
    /** Wakes a sleeping run (`run_wake`): with it, the panel has Wake. */
    wake?(run: string): Promise<unknown>;
    /** Pauses the agent on its session, or hands the session back (`agent_session_lease`): with it,
     * the panel has Pause and Hand back. */
    lease?(session: string, op: 'pause' | 'hand_back'): Promise<unknown>;
    /** The skills the person may start a run from (`skill_list`): with it, the task form offers
     * those that work on the element's target, and the chosen one's inputs. */
    skills?(signal: AbortSignal): Promise<{
        readonly items: readonly AgentSkill[];
    }>;
    /** A clip said aloud, as words (`speech_transcribe`): with it, while `providers` says `speech`,
     * the task and the message box have a microphone. */
    transcribe?(clip: Blob): Promise<string>;
}
export interface AgentMessages {
    readonly title: string;
    readonly noProvider: string;
    readonly task: (target: string) => string;
    readonly taskHelp: string;
    readonly taskRequired: string;
    readonly provider: string;
    readonly providerChoice: (name: string, model: string) => string;
    readonly start: string;
    /** The choice of a skill: its label, the choice of none, one skill's, and its help. */
    readonly skill: string;
    readonly skillNone: string;
    readonly skillChoice: (name: string, description: string) => string;
    readonly skillHelp: string;
    /** The task's label while a skill is chosen: the person's words are added to it. */
    readonly taskMore: string;
    /** An input of the skill left empty. */
    readonly inputRequired: (name: string) => string;
    /** Why the skill chosen is chosen no more: the person may no longer use it, or it no longer
     * works on the element's target. */
    readonly skillGone: (name: string) => string;
    readonly skillNotOn: (name: string, target: string) => string;
    /** The skill changed since the form read it: the version it shows now. */
    readonly skillChanged: (name: string, version: number) => string;
    /** The run in a sentence: what its provider and target say when pointed at (their `title`). */
    readonly run: (task: string, provider: string, model: string) => string;
    /** The run's provider and target, beside its state. */
    readonly meta: (provider: string, target: string) => string;
    /** The run's state in a word, which the pill says: a run's `state`, or while it runs and the
     * agent doesn't act on its session, `paused`, `yours` (its person has it) or `asks` (it asks
     * for a person there). */
    readonly pill: (state: string) => string;
    /** The tokens used, which the meter is named by. */
    readonly tokens: (tokens: number, budget: number) => string;
    readonly stop: string;
    readonly again: string;
    readonly steps: string;
    /** How the keyboard reaches an action's details from the steps: the steps' description. */
    readonly stepsHelp: string;
    readonly confirm: string;
    readonly decline: string;
    /** Said in place of Confirm and Decline when an approver, not the person, decides it. */
    readonly approver: string;
    /** What a held action will do, in plain words: the action's words, and its target (`''` when
     * the words say it). */
    readonly heldWhat: (what: string, target: string) => string;
    /** The held action's card's title, which its plain words go on from (`Your agent wants to`),
     * and under them what holding it means for the person. */
    readonly heldTitle: string;
    readonly heldHelp: string;
    /** Of an action nobody confirmed in time: what its card says under the action, and what holds
     * it anew. */
    readonly lapsed: string;
    readonly askAgain: string;
    /** Said in place of Confirm when the card doesn't have all of a held action. */
    readonly heldCut: string;
    /** What opens the held call as the policy saw it. */
    readonly details: string;
    /** The run's state, in words: `run` has a sleeping run's `wait`. */
    readonly state: (state: string, run: AgentRun) => string;
    /** A step's label, by its event's kind (and `failed`, `refused`, `confirmed`, `declined`,
     * `expired`, `request`). */
    readonly step: (kind: string) => string;
    /** What an action's result whose error is `code` (the API's: `policy_denied`,
     * `target_unavailable`…) means, in a sentence a person reads before the server's own words. */
    readonly failure: (code: string) => string;
    /** Why the run isn't being followed for now, and when it is tried again. */
    readonly trouble: (message: string, seconds: number) => string;
    readonly wake: string;
    /** The link to where the host shows the run's session. */
    readonly watch: string;
    /** A step's time's name, for its link (`moment`). */
    readonly moment: (time: string) => string;
    /** What Pause, Take over and Hand back are a group of. */
    readonly leaseLabel: string;
    readonly pause: string;
    readonly takeOver: string;
    readonly handBack: string;
    /** What Hand back says after Pause, when no person took the session over (without it, `handBack`). */
    readonly resume?: string;
    /** The status while the agent doesn't act on its session: it is `paused`, it `asks` for a
     * person, or a `person` has it (a `desktop` or a `terminal`). */
    readonly held: (lease: 'paused' | 'asks' | 'person', kind: 'desktop' | 'terminal') => string;
    /** Salsa's sentence for the agent's request for a person, by its kind (`captcha`, `2fa`, `login`,
     * `approval`, or any other). */
    readonly request: (kind: string) => string;
    /** What comes before the agent's own words of its request, saying whose they are. */
    readonly requestWords: string;
    /** The message box's label, and its label while the run asks. */
    readonly message: string;
    readonly reply: string;
    readonly messageHelp: string;
    readonly messageRequired: string;
    readonly send: string;
    /** What a message says while it is on its way to the run. */
    readonly sending: string;
    /** The microphones' names, and why no words came. */
    readonly speech: MicrophoneWords;
}
export declare const AGENT_MESSAGES: AgentMessages;
export interface SalsaAgentElementEventMap {
    /** The run followed, at its start and each change of its state; null when there is none, or
     * when the one asked for (the attribute `run`) can't be followed. */
    'salsa-run': CustomEvent<{
        readonly run: AgentRun | null;
    }>;
    /** Each read of the run that brought events: the run as read, and the events it brought (the
     * element's `events` has them all). */
    'salsa-events': CustomEvent<{
        readonly run: AgentRun;
        readonly events: readonly AgentEvent[];
    }>;
}
/**
 * `<salsa-agent>`: an agent on `target`, through `source`. Attributes: `target`, and `run` (the run
 * followed: set it to follow a run already going). Properties: `source`, `messages`, `link`,
 * `takeOver` and `moment`. Focusing the element focuses its task, or its heading when a run is there.
 *
 * Its parts (`::part()`): `head`, and in it `heading`, `state` (the pill that says the run's state
 * in a word), `run` (its provider and target), `actions` (`wake`, `stop`, `again`) and the
 * group `lease` (`pause`, `take-over`, `hand-back` and `watch`); `tokens` (the meter); `status`
 * and `trouble`; `no-provider`; `form` with `skill`, `input` (each of the chosen skill's inputs),
 * `task`, `provider` and `start`; `log`, and in it
 * `steps`, each step a `step` and a `step-KIND` (its event's kind), a message on its way a `step`
 * and a `pending`, `lapsed` (the card of an action nobody confirmed in time), and `held` (the card of an action held for the person, with `confirm` and
 * `decline`); and `message-form` (`message`, `send`).
 */
export declare class SalsaAgentElement extends HTMLElement {
    #private;
    static get observedAttributes(): string[];
    constructor();
    /** The target its runs work on: the attribute `target`. */
    get target(): string;
    set target(value: string);
    /** The id of the run followed (the attribute `run`), `''` for none. Setting it follows that run
     * from its first event, and `''` shows the task form. */
    get run(): string;
    set run(value: string);
    /** The run followed, as last read; null with none. */
    get current(): AgentRun | null;
    /** The run's events read so far. */
    get events(): readonly AgentEvent[];
    /** What a person watches of the run now, on the element's target: its desktop's session, or the
     * terminal its runner opened for them; null with nothing to watch, or once the run ended. */
    get watch(): AgentWatch | null;
    get source(): AgentSource | null;
    set source(value: AgentSource | null);
    get messages(): AgentMessages;
    set messages(value: Partial<AgentMessages>);
    /** Where the host shows what a person watches of the run (`(watch) => string`, a URL): with it,
     * the run's line ends with a link there while there is something to watch. Null (the default):
     * no link. */
    get link(): ((watch: AgentWatch) => string) | null;
    set link(value: ((watch: AgentWatch) => string) | null);
    /** What Take over does (`(watch) => void`): the host shows the run's session (a
     * `<salsa-desktop>` or `<salsa-terminal>` that joins `watch.id`) and takes it over there, with
     * `agent_session_lease`'s `take_over` naming that element's `status.viewer`. Null (the default):
     * no Take over. */
    get takeOver(): ((watch: AgentWatch) => void) | null;
    set takeOver(value: ((watch: AgentWatch) => void) | null);
    /** When a step was, and where the host shows it (`(event) => {time, href}`, or null for a step it
     * has no place for): with it, each step starts with that time, a link there. Set it before the
     * run. Null (the default): no times. */
    get moment(): ((event: AgentEvent) => AgentMoment | null) | null;
    set moment(value: ((event: AgentEvent) => AgentMoment | null) | null);
    /** Reads the providers again (an admin may have set one up). The one chosen stays chosen while
     * it is still there. */
    refreshProviders(): void;
    /** Reads the skills again (the person may have written one, or one may be gone), when the
     * source has them. The one chosen stays chosen while it still works on the target; otherwise
     * none is, and Skill says why. */
    refreshSkills(): void;
    /** Focuses the task, or the heading when a run is there (the form isn't). */
    focus(options?: FocusOptions): void;
    /** Puts the focus where the person acts on the run: on the reply box while the run asks, else
     * on its steps, at their end; with no run, as `focus()`. */
    focusRun(): void;
    /** Sends `text` as the person's words, as Send and Start do (a host's hands-free talk): a
     * message to the run while it goes on, else the task of a new run. Words sent while a start or a
     * message is on its way wait for it, and go in turn: to the run it started, say. What was typed
     * stays in its box. */
    send(text: string): void;
}

// src/agent-model.d.ts
/** A run, as the API's `Run` (the members the panel uses). */
export interface AgentRun {
    readonly id: string;
    readonly task: string;
    readonly target: string;
    readonly provider: string;
    readonly model: string;
    /** `starting`, `running`, `waiting`, `asking`, `sleeping`, `retrying` (its provider couldn't
     * answer, and Salsa asks it again), or how it ended: `done`, `failed`, `stopped`, `budget`,
     * `killed`. */
    readonly state: string;
    /** The confirmation it waits for, or null. */
    readonly waiting: string | null;
    /** The confirmation nobody answered in time, and its action in words: it didn't run, and the
     * run waits for the person to ask again or decline. */
    readonly lapsed?: {
        readonly approval: string;
        readonly text: string;
    } | null;
    readonly tokens: number;
    readonly budget: number;
    /** Its targets, for a run over several (the first is `target`): its `session` and `lease`
     * events name theirs, and the panel watches and leases its own target's. */
    readonly targets?: readonly string[];
    /** While it is `sleeping`: what it waits for (the model's words) and until when (RFC 3339). */
    readonly wait?: {
        readonly what: string;
        readonly until: string;
    } | null;
    /** For a run that is `done` though its last change failed: that change. Its pill says
     * `unfinished`, not `done`. */
    readonly failed_step?: {
        readonly text: string;
    } | null;
}
/** One of a run's events, as the API's `RunEvent`. */
export interface AgentEvent {
    readonly seq: number;
    /** When (RFC 3339): what a host's `moment` reads. */
    readonly at?: string;
    readonly kind: string;
    readonly text: string;
    readonly detail: Readonly<Record<string, unknown>>;
}
/** A skill a run may start from, as the API's `Skill` (the members the panel uses). */
export interface AgentSkill {
    readonly name: string;
    readonly description: string;
    /** The names of its inputs, which a run from it fills in, each with a value. */
    readonly inputs: readonly string[];
    /** The targets it works on; none: any target. */
    readonly targets: readonly string[];
    readonly version: number;
}
/** What a person watches of a run: the id a watch joins (`join()` of `<salsa-desktop>` or
 * `<salsa-terminal>`), the kind of session it is, and the agent session's handle (the lease's). */
export interface AgentWatch {
    readonly id: string;
    readonly kind: 'desktop' | 'terminal';
    readonly session: string;
}
/** The states a run ends in. */
export declare const RUN_ENDED: readonly string[];
/**
 * What a person watches of a run whose events are `events`, on `target` (for a run over several
 * targets; without it, of every event): a desktop's session, or the terminal its runner opened for
 * a person; null while there is nothing to watch (before its session opens, while it sleeps). A
 * host shows it in a `<salsa-desktop>` or `<salsa-terminal>` with `join(watch.id)`.
 */
export declare function agentWatch(events: readonly AgentEvent[], target?: string): AgentWatch | null;

// src/files.d.ts
import type { ErrorDetail, FileSource } from '@salsa/client';
/** @deprecated A file has no largest size. What was the most one transfer moved, for a host that still
 * reads it. */
export declare const MAX_FILE_BYTES: number;
/** The most transfers going at once in a session: the server's `MAX_TRANSFERS`. */
export declare const MAX_TRANSFERS = 4;
/** Where a transfer is: waiting for room, going, or ended (`done`, `failed`, `cancelled`). */
export type TransferState = 'waiting' | 'going' | 'done' | 'failed' | 'cancelled';
/** A transfer, as `salsa-transfer` says it at each change and its `ended` resolves to. */
export interface TransferDetail {
    /** The element's own number for it, from 1. */
    readonly id: number;
    readonly direction: 'upload' | 'download';
    /** The session whose target it moves a file of. */
    readonly session: string;
    /** The path on the target, as asked; once an upload is done, its absolute path. */
    readonly path: string;
    readonly state: TransferState;
    /** The bytes moved so far. */
    readonly done: number;
    /** The bytes in all: an upload's file's size, a download's once the target has said it. */
    readonly total: number;
    /** Why it failed: Salsa's (or the source's) `code`, and its reason in words; else null. */
    readonly error: ErrorDetail | null;
    /** A done download's bytes, for the host to save or show; else null. */
    readonly file: Blob | null;
}
/** A transfer under way: its number, its end, and how to stop it. */
export interface FileTransfer {
    readonly id: number;
    /** Resolves at its end, whatever it is: never rejects. */
    readonly ended: Promise<TransferDetail>;
    /** Stops it: a waiting one at once, a going one on the target too. Nothing once it ended. */
    cancel(): void;
}
/** What a source's error says: its `code` (else `file_source`) and its reason. */
export declare function errorOf(e: unknown): ErrorDetail;
/** A terminal element's transfers: at most `MAX_TRANSFERS` going, the rest waiting in order. */
export declare class Transfers {
    #private;
    /** `tell` hears each transfer at every change. */
    constructor(tell: (detail: TransferDetail) => void);
    /** Uploads `file` to `path` of `session`'s target, through `source`. */
    upload(source: FileSource, session: string, file: Blob, path: string): FileTransfer;
    /** Downloads `path` of `session`'s target, through `source`. */
    download(source: FileSource, session: string, path: string): FileTransfer;
    /** Cancels every transfer that hasn't ended, the waiting ones first: the element's removal. */
    cancelAll(): void;
}
