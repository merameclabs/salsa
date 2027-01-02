// The public API of @salsa/client 0.2.0: tsc's declarations of src/index.ts and every module they reach.

// src/index.d.ts
export { type DialAhead, type PublicJwk, type Ticket, TicketError, type TicketRequest, type TicketSource } from './net/tickets.ts';
export type { ClipboardFormats } from './clipboard.ts';
export { type ClipboardDetail, type DesktopSize, type ErrorDetail, type LeaseDetail, type LeaseRequestKind, type NoticeDetail, type PromptDetail, type ReadyDetail, SalsaSession, type SessionEventMap, type SessionOptions, type SessionStatus, type StatusDetail, type TerminalSize, type Transport, } from './session.ts';
export { DEFAULT_ESCAPE_CHORD, type EscapeChord, parseEscapeChord } from './escape.ts';
export { type ListenOptions, MAX_CLIP_MS, type Microphone, type MicrophoneOptions, type MicrophoneWords, listen, microphone } from './speech.ts';
export { type PrepareOptions, prepareSessions } from './workers.ts';
export { exactScriptUrl } from './trusted-types.ts';
export type { WatchersDetail, WatchersParticipant } from './watchers.ts';
export { type GapDetail, type TerminalEventMap, type TerminalGap, TerminalSession, type TerminalSessionOptions } from './terminal-session.ts';
export type { TerminalTheme } from './terminal-theme.ts';
export { type DesktopDetails, type DesktopEgress, type DesktopEventMap, type DesktopFullscreenOptions, DesktopSession, type DesktopSessionOptions, type DesktopZoom, type KeyboardLayoutSetting, } from './desktop-session.ts';
export type { KeyboardLayoutId } from './swp/index.ts';
export { type CheckpointPicture, type NoCheckpoint, type Rgba, type PlayerEventMap, type PlayerOptions, type PlayerSpeed, type PlayerState, type PlayerStateDetail, type PlayerTimeDetail, type PlayerTimelineDetail, RecordingPlayer, type RecordingKind, type RecordingRequest, type RecordingSource, type TimelineEntry, } from './player/recording-player.ts';
export { type PlaybackGrant, type PlaybackGrantSource, playbackSource } from './player/playback-source.ts';
export { type FileDownloadRequest, type FileGrant, type FileGrantSource, type FileSource, type FileUploadRequest, type FileUploaded, fileGrantAccess, fileGrantSource, } from './files.ts';
export { bestWay, type DownloadOptions, droppedFiles, ended, type FileMove, FileMoves, type FileMovesEventMap, type FileMoveState, type FilesAccess, type FilesCopied, type FilesNotice, type FilesOffer, type FileWay, type FileWayOffer, type FolderEntry, type FolderListing, type IfExists, type Picked, pickedFiles, type PickedFile, type SessionLink, type UploadOptions, } from './file-transfers.ts';
export { shown } from './shown.ts';

// src/net/tickets.d.ts
/** The browser's public proof-of-possession key, as the ticket's `cnf` binds it. */
export interface PublicJwk {
    readonly kty: 'EC';
    readonly crv: 'P-256';
    readonly x: string;
    readonly y: string;
}
/** What the library asks its host for: one ticket per attachment. */
export type TicketRequest = {
    readonly kind: 'open';
    readonly target: string;
    readonly jwk: PublicJwk;
} | {
    readonly kind: 'join';
    readonly session: string;
    readonly jwk: PublicJwk;
} | {
    readonly kind: 'resume';
    readonly session: string;
    readonly viewer: string;
    readonly jwk: PublicJwk;
};
/** A ticket, as `POST /api/v1/embed/tickets` answers it. */
export interface Ticket {
    readonly ticket: string;
    /** `wss://AUTHORITY/swp` (`ws://` from Salsa on plain `http://localhost`); WebTransport is the
     * same URL with `https:`. */
    readonly url: string;
    /** Beside a `url` that names the session's node's own URL, the instance's
     * (`wss://AUTHORITY/swp`), where the session connects over WSS when it can't reach that one
     * (`FALLBACK_DELAY_MS`). */
    readonly fallback_url?: string | null;
    readonly edge: string;
    readonly webtransport: {
        readonly certificate_hashes: readonly string[];
    } | null;
}
/** Asks the host for a ticket. `signal` aborts when the session closes, is disposed, or a newer
 * request replaces this one. The function's `dialAhead` property, if it has one (a string, or a
 * `DialAhead`): where the host expects the tickets to go. The session connects there at each
 * launch while the ticket is asked, as it would with such a ticket; the ticket goes on that
 * connection if it names the same URL and the same WebTransport, and otherwise it is closed
 * unused, having sent nothing. */
export type TicketSource = (request: TicketRequest, signal: AbortSignal) => Promise<Ticket>;
/** Where a host expects its tickets to go (a `TicketSource`'s `dialAhead`): a ticket's `url`
 * (`wss://AUTHORITY/swp`), and its `webtransport`: the certificate hashes the tickets will offer
 * (the session then races WebTransport and WSS there, as it does with a ticket), or null or absent
 * when they'll offer none (it dials WSS alone). A string is the URL, with no WebTransport. */
export interface DialAhead {
    readonly url: string;
    readonly webtransport?: {
        readonly certificate_hashes: readonly string[];
    } | null;
}
/** `value` as where to dial ahead: its URL as `URL` writes it, and its 64-hex hashes; null for
 * anything else, or a URL the connection may not dial (`dialable`). */
export declare function checkDialAhead(value: unknown): {
    url: string;
    hashes: string[];
} | null;
/** What a ticket source throws for a refusal it can name; `code` becomes the session's error. */
export declare class TicketError extends Error {
    readonly code: string;
    constructor(code: string, message?: string);
}
/** The longest ticket the edge takes (`MAX_TICKET_LEN`), in bytes. */
export declare const MAX_TICKET_BYTES = 4096;
/** A ticket that passed `checkTicket`: what the connection dials and sends. */
export interface CheckedTicket {
    ticket: string;
    url: string;
    /** `fallback_url`, or null. */
    fallback: string | null;
    edge: string;
    hashes: string[];
}
/** Whether `url` is a URL the connection dials: `wss:`; or `ws:` to a loopback host from a page
 * served over plain `http:`, as Salsa's quick start serves `http://localhost` (a secure context,
 * with nothing beyond the machine on the way). An `https:` page never gets a `ws:` URL. */
export declare function dialable(url: URL, page?: {
    readonly protocol?: string;
} | undefined): boolean;
/** `value` as a ticket the connection can use, or null: `ticket` a string of at most 4,096
 * bytes, `url` a URL it may dial (`dialable`), `fallback_url` absent, null or one too, `edge` a
 * string, and `webtransport` null or 64-hex hashes. */
export declare function checkTicket(value: unknown): CheckedTicket | null;
/** The longest a ticket asked ahead of its `Open` (a session's `open()`: `Link.launchAhead`,
 * `SwpConnection.launchAhead`) waits for it: after that it is given up, and the `Open` launches
 * anew. An `Open` follows in a few tens of milliseconds, once the page knows what it can draw; a
 * ticket lives a minute. */
export declare const LAUNCH_AHEAD_MS = 5000;

// src/clipboard.d.ts
import type { Timers } from './pointer.ts';
/** How long a copy chord waits for the desktop's text. */
export declare const COPY_WAIT_MS = 2000;
/** One copy's formats (the rich clipboard): each optional, at least one present. */
export interface ClipboardFormats {
    readonly text?: string;
    readonly html?: string;
    /** A PNG. */
    readonly png?: Uint8Array;
}
/** Whether `clip` has a format beyond text. */
export declare function isRich(clip: ClipboardFormats): boolean;
/** The formats `clip` has, as the audit names them: `text`, `html`, `image`. */
export declare function formatsOf(clip: ClipboardFormats): string[];
/** `content`'s formats as the wire takes them, from a host's `paste()`: each text a string that
 * isn't empty, and the image a PNG's bytes; anything else is left out. */
export declare function pasteable(content: ClipboardFormats): ClipboardFormats;
/** The MIME types and data of a `ClipboardItem` with every format of `clip`. */
export declare function clipboardItemData(clip: ClipboardFormats): Record<string, Blob>;
/** The clipboard, as the rules use it. */
export interface ClipboardApi {
    /** `navigator.clipboard.writeText`. */
    writeText(text: string): Promise<void>;
    /** `navigator.clipboard.write` of one `text/plain` item whose value is `text`: it settles
     * once the promise has, and rejects if the promise does or the browser refuses. */
    writePromised(text: Promise<string>): Promise<void>;
    /** `navigator.clipboard.write` of one item with every format of `clip` (a rich copy). */
    write(clip: ClipboardFormats): Promise<void>;
}
/** What the test hook's `desktopClipboard()` gives. */
export interface ClipboardStats {
    /** Texts sent to the target. */
    sent: number;
    /** Texts received from the target. */
    received: number;
    /** Writes to the local clipboard that worked. */
    written: number;
    /** How many of them went through a copy chord's promise. */
    promised: number;
    /** Writes the browser refused. */
    failed: number;
    /** Of `sent` and `received`, those with a format beyond text (the rich clipboard). */
    richSent: number;
    richReceived: number;
}
export declare class DesktopClipboard {
    #private;
    constructor(api: ClipboardApi, timers: Timers);
    /** A text went to the target; `rich`, with a format beyond it. */
    sent(rich?: boolean): void;
    /** A copy chord, in its key event's handler: the local clipboard takes the desktop's next
     * text, if one comes within `COPY_WAIT_MS`. */
    copyChord(): void;
    /** A rich copy from the target (a `Rich`): written with every format, directly, as a chord's
     * promise can't carry them. */
    receivedRich(clip: ClipboardFormats): void;
    /** A `Text` from the target. */
    received(text: string): void;
    /** The session ended: nothing waits. */
    end(): void;
    stats(): ClipboardStats;
}

// src/pointer.d.ts
import type { PointerInput } from './net/protocol.ts';
/** The most motion `Pointer`s: one per this many milliseconds. */
export declare const MOTION_INTERVAL_MS = 4;
/** Wheel pixels per notch. */
export declare const NOTCH_PX = 50;
/** Pixels per line of a line-mode wheel delta. */
export declare const LINE_PX = 19;
/** DOM `MouseEvent.buttons` as SWP's: left 1, middle 2, right 4. */
export declare function swpButtons(domButtons: number): number;
/** The surface pixel under (clientX, clientY), for a canvas at `rect` showing a surface of
 * `width` × `height`, clamped to the surface. */
export declare function surfacePoint(clientX: number, clientY: number, rect: {
    left: number;
    top: number;
    width: number;
    height: number;
}, width: number, height: number): {
    x: number;
    y: number;
};
/** The clock and timer the sender uses. */
export interface Clock {
    now(): number;
    setTimeout(fn: () => void, ms: number): unknown;
    clearTimeout(handle: unknown): void;
}
/** The clock's timers alone, for what never asks the time. */
export type Timers = Pick<Clock, 'setTimeout' | 'clearTimeout'>;
export declare const realClock: Clock;
export declare class PointerSender {
    #private;
    constructor(send: (p: PointerInput) => void, clock?: Clock);
    /** Pointer lock, on or off: while it is on, every `Pointer` carries relative motion. */
    lock(on: boolean): void;
    /** Motion to (x, y): sent now, or within 4 ms with the latest position. Under pointer lock it
     * moved (dx, dy), whole desktop pixels, which are summed until it is sent. */
    move(x: number, y: number, dx?: number, dy?: number): void;
    /** A press or release: the buttons now held, at (x, y), sent at once. */
    buttonsAt(x: number, y: number, buttons: number): void;
    /** A wheel event's deltas, in pixels, at (x, y): one `Pointer` per whole notch, at once. */
    wheel(x: number, y: number, dx: number, dy: number): void;
    /** The page lost focus: if a button is held, a `Pointer` with none, at the last position. */
    releaseButtons(): void;
}
/** A wheel event's deltas in pixels: lines count 19 px, pages the canvas's CSS size. */
export declare function wheelPixels(deltaX: number, deltaY: number, deltaMode: number, page: {
    width: number;
    height: number;
}): {
    dx: number;
    dy: number;
};
/** The arrow a remote pointer shows without a shape: its tip at the position. */
export declare const ARROW: {
    readonly width: 12;
    readonly height: 19;
};
/** Where a remote pointer is drawn, in desktop pixels (1 CSS px each, as the canvas). */
export interface PointerBox {
    left: number;
    top: number;
    width: number;
    height: number;
    /** No shape (or a 0 × 0 one): the arrow, its tip at the position. */
    arrow: boolean;
}
/** A watched desktop's pointer at (x, y): the session's cursor shape with
 * its hotspot at the position; with no shape, or a 0 × 0 one, a 12 × 19 arrow with its tip
 * there. */
export declare function remotePointerBox(shape: {
    width: number;
    height: number;
    hot_x: number;
    hot_y: number;
} | null, x: number, y: number): PointerBox;
/** Sizes `canvas` to `box` and paints the pointer in it: `shape`'s pixels, or the arrow. */
export declare function paintPointer(canvas: HTMLCanvasElement, shape: {
    width: number;
    height: number;
    pixels: ArrayLike<number>;
} | null, box: PointerBox): void;
/** The pixels of `shape` that invert what is under them (SWP's transparent white: an XOR cursor's),
 * opaque white, and the rest clear: the layer blended `difference` over the desktop. Null when
 * none inverts. */
export declare function invertLayer(pixels: ArrayLike<number>): Uint8ClampedArray<ArrayBuffer> | null;
/**
 * A pointer drawn over the desktop: a watched session's (the remote pointer), and the drawn
 * cursor (design §9), a shape CSS can't show or the cursor under pointer lock.
 *
 * - A layer the size of the shown canvas, over it, clips what it draws to the desktop, so that a
 *   pointer at its edge never makes the panel scroll. It takes none of the pointer's events.
 * - In it, the shape's pixels on one canvas (`canvas`), and its inverting pixels in white on
 *   another, blended `difference`: they invert the desktop's pixels under them, as the host's own
 *   XOR cursor does. A layer that isn't a stacking context keeps the desktop their backdrop.
 */
export declare class PointerOverlay {
    #private;
    /** The shape's pixels (the arrow without one). */
    readonly canvas: HTMLCanvasElement;
    /** An overlay in `root`, hidden; `testId` names its canvas. */
    constructor(root: HTMLElement, testId: string);
    /** Whether it is hidden. */
    get hidden(): boolean;
    hide(): void;
    /** Covers `over`, the shown canvas, where it is now: at each `show`, and while it shows, when
     * the canvas's size or place changed (a new size's picture, a box that fits it anew, a desktop
     * that stands in its box's middle), so that the layer is never left larger than the canvas, or
     * beside it. */
    place(over: HTMLElement): void;
    /** Shows `shape` at `box` over `over`, the shown canvas: a shape's pixels are desktop pixels,
     * at `k` to a CSS px; the arrow keeps its CSS size. */
    show(shape: {
        width: number;
        height: number;
        pixels: ArrayLike<number>;
    } | null, box: PointerBox, k: number, over: HTMLElement): void;
    /** Moves to the place its next `show` gives over `ms`, not at once (Follow along's glide). */
    glide(ms: number): void;
    /** Paints the shape again at its next `show` (the factor it shows at changed). */
    repaint(): void;
}

// src/net/protocol.d.ts
import type { DiffFields, HeldAck } from './still-ack.ts';
import type { NetAudioStats } from '../audio/protocol.ts';
import type { ClipboardFormats } from '../clipboard.ts';
import type { DialAhead, TicketRequest } from './tickets.ts';
import type { TransportMode, TransportName } from './transport.ts';
import type { Appearance, CursorShape, Egress, KeyboardLayoutId, Key, LeaseRequest, LeaseState, Modes, Mouse, VisibilityState, Notice, Pointer, Role, Marks, Act, VideoCodec, FilesMessage } from '../swp/index.ts';
/** `idle` until the first launch: the page connects only to attach. */
export type ConnStatus = 'idle' | 'connecting' | 'connected' | 'reconnecting' | 'closed' | 'error';
/** Where a connection went (`NetState.path`). */
export type NetPath = 'direct' | 'fallback';
export interface NetState {
    status: ConnStatus;
    /** The negotiated SWP version, once connected. */
    version: number | null;
    /** What carries the connection: null until one has been chosen, then the current or the last
     * one's. */
    transport: TransportName | null;
    /** Where it goes, for a ticket that named the session's node's own URL:
     * `direct` there, or `fallback` to the instance's (the node's didn't answer); null for any other
     * ticket, which names the instance's URL alone. The current connection's, or the last one's. */
    path: NetPath | null;
    /** The close code, once closed: a WebSocket's, or a WebTransport session's. */
    closeCode?: number;
    /** Why the connection ended, for people. */
    detail?: string;
}
/** A session's lifecycle. `prompt`: the target asks keyboard-interactive questions, from an
 * `AuthPrompt` until it is answered (then `connecting` again), or until the session opens or
 * fails. */
export type SessionStatus = 'connecting' | 'prompt' | 'open' | 'closed' | 'error';
/** Whether a session is opening or open: another can't be opened or joined meanwhile. */
export declare function sessionBusy(status: SessionStatus | undefined): boolean;
/** A round of the target's questions, as `AuthPrompt` carries it: the text is the target's. */
export interface PromptState {
    round: number;
    name?: string;
    instruction?: string;
    /** Each prompt, and whether its answer may be shown as it is typed. */
    prompts: {
        text: string;
        echo: boolean;
    }[];
}
/** Why an RDS broker's redirect wasn't followed ([`SessionState.redirect`]). */
export type Redirect = 'no_session_hosts' | 'unnamed_session_host' | 'unlisted_session_host' | 'session_host_pin' | 'redirected_again';
/** Why a Proxmox console didn't open ([`SessionState.proxmox`]). */
export type Proxmox = 'proxmox_not_running' | 'proxmox_refused' | 'proxmox_token';
export interface SessionState {
    status: SessionStatus;
    /** The target's name, or the session id when joined. */
    target: string;
    sessionId?: string;
    /** The session's recording when its id isn't `sessionId`: a tty job's watch session's, which
     * its `Joined` names. */
    recording?: string;
    role?: Role;
    /** The `Error` code of a failed `Open` or `Join`, a failed launch's (`unknown_target`,
     * `unknown_session`, `unauthenticated`, `busy`, `launch_failed`, `ticket_refused`), or the
     * `Closed` reason of one that broke. */
    error?: string;
    /** A `certificate_mismatch`'s certificate the target presented: its SHA-256, in lowercase hex
     * (the `Error`'s message, SWP §7a). */
    presented?: string;
    /** Why a `target_unsupported`'s target is: `legacy` (a lean session's RDP host draws without
     * the graphics pipeline) or `drawing` (it draws with something Salsa doesn't relay yet), the
     * `Error`'s message (SWP §7a). */
    unsupported?: 'legacy' | 'drawing';
    /** Why a `target_unreachable`'s target is: `waiting` (a computer an enrolment key enrolled waits
     * for an admin to admit it) or `offline` (a computer's Salsa client isn't connected), the
     * `Error`'s message (SWP §7a). */
    unreachable?: 'waiting' | 'offline';
    /** Why an RDS broker's redirect wasn't followed (the `Error`'s message, SWP §7a), each with its
     * own code: `no_session_hosts` and `unnamed_session_host` (`target_unsupported`: the target
     * lists no session hosts; an address without the host's FQDN), `unlisted_session_host`
     * (`target_denied`: a host not listed), `session_host_pin` (`certificate_mismatch`: the session
     * host's certificate isn't its pin) and `redirected_again` (`target_protocol`). */
    redirect?: Redirect;
    /** Why a Proxmox VE guest's console didn't open (the `Error`'s message, SWP §7a), each with its
     * own code: `proxmox_not_running` (`target_unreachable`: the guest isn't running),
     * `proxmox_refused` (`target_unreachable`: the Proxmox API refused the console for another
     * reason, such as a guest or a node it doesn't have) and `proxmox_token` (`auth_failed`: the
     * Proxmox API refused the target's API token). */
    proxmox?: Proxmox;
    /** The shell's exit status or signal, once it has exited. */
    exitStatus?: number;
    exitSignal?: string;
    /** A desktop session: its main channel is 16, the display. */
    desktop?: boolean;
    /** This page's viewer slot, once attached. */
    viewerId?: string;
    /** A watched agent's session: its lease, from its first `Lease` on. */
    lease?: LeaseState;
    /** Its agent's open request for a person, as the newest `Lease` has it. */
    leaseRequest?: LeaseRequest | undefined;
    /** The attachment's newest participant list, from its first `Watchers`
     * on. */
    watchers?: WatchersState | undefined;
    /** A watched desktop's agent's marks, as the newest `Marks` has them. */
    marks?: Marks | undefined;
}
/** A `Watchers`, and whether it came with the attachment: right after its
 * `Opened`, `Joined` or `Resumed`, before any display, video, cursor or terminal message but the
 * terminal's `Modes`, which the server sends first. */
export interface WatchersState {
    count: number;
    numbers: number[];
    names: string[];
    roles: Role[];
    you: number;
    withAttachment: boolean;
}
/** A key event, as `Key` carries it. */
export type KeyInput = Omit<Key, 'type'>;
/** A mouse event, as `Mouse` carries it. */
export type MouseInput = Omit<Mouse, 'type'>;
/** The browser's look (see theme.ts), as `Appearance` carries it. */
export type AppearanceState = Omit<Appearance, 'type'>;
/** What the program asked for, as `Modes` carries it. */
export type ModesState = Omit<Modes, 'type'>;
/** A side-effect notice, as `Notice` carries it. */
export type NoticeState = Omit<Notice, 'type'>;
/** A desktop's pointer, as `Pointer` carries it. */
export type PointerInput = Omit<Pointer, 'type'>;
/** A `Pointer` the page sent, for the test hook: its number, whether it went as a
 * datagram or on the main stream, its buttons and wheel, and when (`performance.timeOrigin +
 * performance.now()`). */
export interface PointerSent {
    seq: number;
    via: 'datagram' | 'stream';
    buttons: number;
    wheel: number | null;
    at: number;
}
/** A desktop's cursor, as `CursorShape` carries it. */
export type CursorState = Omit<CursorShape, 'type'>;
/** Main thread → worker. */
export type ToWorker = 
/** Sets the worker up; it connects when it launches, with a ticket it asks the page for
 * (`ticket`). `ring`, when the page is cross-origin isolated: the buffer of the worker's ring
 * (ring.ts). `keys`: the session's non-extractable proof-of-possession key pair (pop.ts).
 * `transport`: the session's transport mode (transport.ts). `dialAhead`: where its tickets are
 * expected to go, connected to at each launch (`SwpConnection.dialAhead`). */
{
    type: 'init';
    keys: CryptoKeyPair;
    ring?: SharedArrayBuffer;
    transport: TransportMode;
    dialAhead?: string | DialAhead | null | undefined;
}
/** The page's answer to the worker's `ticket` request `id`: the host's
 * ticket, or its failure: a `TicketError`'s code, or null for any other failure. */
 | {
    type: 'ticket';
    id: number;
    ticket: unknown;
    error: {
        code: string | null;
        message: string;
    } | null;
} | {
    type: 'open';
    target: string;
    cols: number;
    rows: number;
}
/** An `open` or `openDesktop` of `target` follows: its ticket is asked, and its connection
 * dialed, now (`SwpConnection.launchAhead`). */
 | {
    type: 'launchAhead';
    target: string;
}
/** Opens a desktop session: `Open` carries the target and the page's egress,
 * and for an rdp target the desktop size to ask for and, in physical mode with a
 * known layout, the keyboard layout. */
 | {
    type: 'openDesktop';
    target: string;
    egress: Egress;
    size?: [number, number];
    keyboard?: KeyboardLayoutId;
    /** An rdp target: `Open` asks for its sound if the page can play it. */
    audio?: boolean;
    /** An rdp target: `Open.scale`, with `size` in device pixels. */
    scale?: number;
}
/** The port to the audio worklet, where decoded frames go. */
 | {
    type: 'audioPort';
    port: MessagePort;
}
/** Whether the page can play Opus (the worker checks its own `AudioDecoder` too), and
 * (AAC passthrough) AAC-LC as well. */
 | {
    type: 'audioAsk';
    asked: boolean;
    aac?: boolean;
}
/** The codecs of the gateway's video that the page decodes: `video` on its desktop `Open`s,
 * and on every `Join` and `Resume`. */
 | {
    type: 'videoAsk';
    codecs: VideoCodec[];
}
/** The audio context's output latency, in ms, for `AudioDelay`. */
 | {
    type: 'audioLatency';
    ms: number;
}
/** A test hook: discard every n-th channel-7 datagram received; 0 stops it. */
 | {
    type: 'dropAudioDatagrams';
    n: number;
}
/** The port to the display worker: channel-16 and channel-17 payloads go there
 * (display/protocol.ts). */
 | {
    type: 'displayPort';
    port: MessagePort;
}
/** A desktop's pointer and keys, for channel 1. */
 | {
    type: 'pointer';
    pointer: PointerInput;
}
/** `code`: the key's set-1 scancode, or null (composed text, a key with none). */
 | {
    type: 'keysym';
    keysym: number;
    down: boolean;
    code: number | null;
}
/** An RDP desktop's keys in physical mode: set-1 scancodes. */
 | {
    type: 'scancode';
    code: number;
    down: boolean;
}
/** An RDP desktop's lock states: channel 1's `Sync`. */
 | {
    type: 'sync';
    locks: number;
}
/** The desktop the page that owns its size now wants: channel 1's `Resize`. */
 | {
    type: 'desktopResize';
    width: number;
    height: number;
    scale: number;
}
/** The local clipboard's text, at a paste into a desktop: channel 6's `Text`. */
 | {
    type: 'clipboardText';
    text: string;
}
/** The local clipboard's formats with HTML or an image (the rich clipboard): channel 6's
 * `Rich`. */
 | {
    type: 'clipboardRich';
    clip: ClipboardFormats;
}
/** The display worker found a broken display rule: the connection closes with 4000. */
 | {
    type: 'badDisplay';
    reason: string;
}
/** Joins a session; `egress` goes with the `Join` and every `Resume` after it. */
 | {
    type: 'join';
    sessionId: string;
    egress: Egress;
} | {
    type: 'key';
    key: KeyInput;
} | {
    type: 'mouse';
    mouse: MouseInput;
} | {
    type: 'focus';
    focused: boolean;
}
/** The controller sends it now (if attached) and after each resume; `Open` carries it. */
 | {
    type: 'appearance';
    appearance: AppearanceState;
} | {
    type: 'paste';
    text: string;
    seq?: number;
} | {
    type: 'resize';
    cols: number;
    rows: number;
}
/** The diff `seq` is in the emulator. */
 | {
    type: 'ack';
    seq: number;
} | {
    type: 'close';
}
/** The answers to round `round`'s prompts, in order. */
 | {
    type: 'answer';
    round: number;
    answers: string[];
}
/** Close the socket as if the network dropped; the worker resumes. With `fresh`, the
 * resume carries no `display_seq`, so the display stream starts again. */
 | {
    type: 'drop';
    fresh?: boolean;
}
/** The page's lifecycle: its visibility, and a lost picture. */
 | {
    type: 'visibility';
    state: VisibilityState;
} | {
    type: 'lost';
}
/** Follow along: a watcher's pace for the agent, sent after each
 * resume while on. */
 | {
    type: 'followAlong';
    on: boolean;
}
/** The emulator was replaced: resume from nothing (`last_seq` 0), for a full diff. */
 | {
    type: 'resync';
};
/** A `Diff` for the main thread's emulator. */
export type DiffUpdate = DiffFields;
/** Worker → main thread. */
export type FromWorker = {
    type: 'state';
    state: NetState;
} | {
    type: 'session';
    state: SessionState;
}
/** `acks`: the `echo_ack`s the worker held meanwhile (still-ack.ts), each with when it came:
 * judged before the diff is applied, as of then. */
 | {
    type: 'diff';
    diff: DiffUpdate;
    acks?: HeldAck[];
}
/** `echo_ack`s the worker held, with no diff to go ahead of: their hold ran out, or
 * predictions are shown again. */
 | {
    type: 'echoAcks';
    acks: HeldAck[];
} | {
    type: 'modes';
    modes: ModesState;
} | {
    type: 'notice';
    notice: NoticeState;
}
/** What the session's files have to say (control types 21 to 26). */
 | {
    type: 'files';
    message: FilesMessage;
} | {
    type: 'clipboard';
    text: string;
}
/** What was copied on a desktop's target (channel 6's `Text` or `Rich`): the
 * controller's alone. */
 | {
    type: 'desktopClipboard';
    clip: ClipboardFormats;
}
/** A round of the target's keyboard-interactive prompts, for the session's opener. */
 | {
    type: 'prompt';
    prompt: PromptState;
}
/** The smoothed round trip of the client's own pings (RFC 6298), in milliseconds. */
 | {
    type: 'rtt';
    srtt_ms: number;
}
/** A desktop's cursor shape (channel 4). */
 | {
    type: 'cursor';
    cursor: CursorState;
}
/** Where a desktop's pointer is (channel 4's `CursorPosition`). */
 | {
    type: 'cursorPosition';
    x: number;
    y: number;
}
/** What a watched agent just did (channel 4's `Act`). */
 | {
    type: 'act';
    act: Act;
}
/** A `Pointer` the page sent, for the test hook. */
 | {
    type: 'pointerSent';
    sent: PointerSent;
}
/** The sound's counts: at an attachment's first frame (`first`), then at most every
 * 200 ms. Whether the worker asked for sound. */
 | {
    type: 'audio';
    stats: NetAudioStats;
    first: boolean;
} | {
    type: 'audioAsked';
    asked: boolean;
}
/** Asks the page's ticket source for a ticket; the page answers with a
 * `ticket` message of the same `id`. */
 | {
    type: 'ticketRequest';
    id: number;
    request: TicketRequest;
}
/** The request `id` was replaced or the connection went: the page aborts its source's signal. */
 | {
    type: 'ticketAbort';
    id: number;
};
/** What the worker posts: a message with its number, or a wake when the ring holds new ones. */
export type Posted = {
    seq: number;
    message: FromWorker;
} | {
    wake: true;
};

// src/net/still-ack.d.ts
import type { Diff } from '../swp/terminal.ts';
/** A diff as the page gets it. `still`: it changes nothing the page has (it only places the
 * cursor where the last diff left it), so the page needn't write it or ask for a frame. */
export type DiffFields = Omit<Diff, 'type'> & {
    still?: boolean;
};
/** The longest an ack is held with no diff to go ahead of: under the 2 s at which the page gives
 * a prediction up as unjudged (typeahead.ts's `EXPIRY_MIN_MS`). */
export declare const HOLD_MS = 1000;
/** An ack that was held: the input's `seq`, and when the worker got it (ms since the Unix epoch,
 * `performance.timeOrigin + performance.now()`, which is the same instant on any thread). */
export interface HeldAck {
    seq: number;
    at: number;
}
/** `setTimeout` and `clearTimeout`, or a test's. */
export interface Timers {
    set(f: () => void, ms: number): unknown;
    clear(timer: unknown): void;
}
export declare class StillAcks {
    #private;
    /** `handOver` gives the page acks with no diff: when their hold runs out, or predictions are
     * shown again. `now` is the worker's clock, in ms since the Unix epoch. */
    constructor(handOver: (acks: HeldAck[]) => void, now: () => number, timers?: Timers);
    /**
     * The round trip the page was just told (`srttMs`): whether it could show predictions is the
     * page's own rule (typeahead.ts: on above an SRTT of 16 ms, off at 8 ms or below, and never
     * before a first sample), kept here too, so that the page needn't tell. Where the page shows
     * none for another reason (it isn't the session's controller), no ack comes at all. When
     * predictions could be shown again, what is held is handed over at once.
     */
    srtt(srttMs: number): void;
    /** Whether acks go to the page as they come. */
    setPrompt(prompt: boolean): void;
    /**
     * A diff from the server. Null: it changes nothing and its ack is held; the caller sends its
     * `Ack` and gives the page nothing. Otherwise it goes to the page, after the acks returned
     * (those held, oldest first; often none).
     */
    take(diff: DiffFields): HeldAck[] | null;
    /** A new attachment: nothing is known of the page's screen, and nothing is held. */
    reset(): void;
}

// src/swp/terminal.d.ts
import { MessageWriter } from './message.ts';
export declare const TerminalMsgType: {
    readonly Input: 1;
    readonly Resize: 2;
    readonly Output: 3;
    readonly Diff: 4;
    readonly Ack: 5;
    readonly Key: 6;
    readonly Paste: 7;
    readonly Appearance: 8;
    readonly Mouse: 9;
    readonly Focus: 10;
    readonly Modes: 11;
    readonly Notice: 12;
    readonly Clipboard: 13;
};
/** The most bytes one `Input` carries. */
export declare const MAX_INPUT: number;
/** The longest `Paste.text`, in UTF-8 bytes. */
export declare const MAX_PASTE: number;
/** The longest `Clipboard.text`, in UTF-8 bytes. */
export declare const MAX_CLIPBOARD: number;
/** The longest `Notice.kind` and `Notice.detail`, in UTF-8 bytes. */
export declare const MAX_NOTICE_FIELD = 64;
/** The number of colours in a theme: foreground, background, cursor, then palette 0–15. */
export declare const THEME_LEN = 19;
/** The largest `cell_px` dimension, in device pixels; both are at least 1. */
export declare const MAX_CELL_PX = 1024;
/** The most `Modes.mouse` can be. */
export declare const MAX_MOUSE_LEVEL = 4;
/** `Key.mods` bits. */
export declare const Mods: {
    readonly shift: 1;
    readonly alt: 2;
    readonly ctrl: 4;
    readonly meta: 8;
};
/** `Key.action`: 0 press, 1 repeat, 2 release. */
export declare const KeyAction: {
    readonly press: 0;
    readonly repeat: 1;
    readonly release: 2;
};
/** `Mouse.action`. */
export declare const MouseAction: {
    readonly press: 0;
    readonly release: 1;
    readonly motion: 2;
};
/** `Mouse.button`. */
export declare const MouseButton: {
    readonly none: 0;
    readonly left: 1;
    readonly middle: 2;
    readonly right: 3;
    readonly wheelUp: 4;
    readonly wheelDown: 5;
    readonly wheelLeft: 6;
    readonly wheelRight: 7;
    readonly back: 8;
    readonly forward: 9;
};
export declare const NOTICE_ACTIONS: readonly ['blocked', 'allowed'];
export type NoticeAction = (typeof NOTICE_ACTIONS)[number];
/** Retired: the server answers it with `Error{code: "unsupported"}`. */
export interface Input {
    type: 'Input';
    data: Uint8Array;
}
/** Only the controller's count. */
export interface Resize {
    type: 'Resize';
    cols: number;
    rows: number;
}
/** Retired: the server never sends it. */
export interface Output {
    type: 'Output';
    data: Uint8Array;
}
/** A screen update: restricted-VT `data` against the last state this viewer was sent. */
export interface Diff {
    type: 'Diff';
    seq: number;
    epoch: number;
    cols: number;
    rows: number;
    data: Uint8Array;
    full: boolean;
    /** Lines the diff skipped: `[first_line, count]`, with count ≥ 1. */
    gap?: [number, number];
    /** The screen's current foreground, background and cursor colours, each `0xRRGGBB`: in a full
     * diff and whenever they change. */
    colors?: [number, number, number];
    /** The highest input `seq` the server wrote to the program at least 50 ms before it took this
     * diff's screen (≥ 1). The controller's diffs only. */
    echo_ack?: number;
}
/** Sent once the diff `seq` is in the client's emulator. */
export interface Ack {
    type: 'Ack';
    seq: number;
}
export interface Key {
    type: 'Key';
    /** `KeyboardEvent.key`. */
    key: string;
    /** `KeyboardEvent.code`. */
    code: string;
    mods: number;
    /** The composed text (IME), if any. */
    text?: string;
    action: number;
    /** The input's number (≥ 1), on presses and repeats from the controller's page. Key presses,
     * repeats and pastes share one sequence, from 1 per session, carried across a resume. */
    seq?: number;
}
export interface Paste {
    type: 'Paste';
    text: string;
    /** The input's number (≥ 1); see `Key.seq`. */
    seq?: number;
}
/** The browser's look; the controller's only. */
export interface Appearance {
    type: 'Appearance';
    /** Foreground, background, cursor, then palette 0–15, each `0xRRGGBB`. */
    theme: number[];
    /** The cell's width and height in device pixels. */
    cell_px: [number, number];
}
/** A mouse event; the controller's only. Positions are device pixels from the text area. */
export interface Mouse {
    type: 'Mouse';
    action: number;
    button: number;
    mods: number;
    x: number;
    y: number;
}
/** The controller's focus changed. */
export interface Focus {
    type: 'Focus';
    focused: boolean;
}
/** What the program asked for: how much mouse input to send, focus reports, alternate scroll, key
 * releases. */
export interface Modes {
    type: 'Modes';
    /** 0 none, 1 X10, 2 normal, 3 button motion, 4 any motion. */
    mouse: number;
    focus: boolean;
    alt_scroll: boolean;
    /** The program asked for key releases (kitty's event types): only then are they sent. */
    releases: boolean;
}
/** A side effect the remote program tried, and what the policy did. */
export interface Notice {
    type: 'Notice';
    kind: string;
    action: NoticeAction;
    count: number;
    detail?: string;
}
/** Text the remote program copied; to the controller only. */
export interface Clipboard {
    type: 'Clipboard';
    text: string;
}
export type TerminalMessage = Input | Resize | Output | Diff | Ack | Key | Paste | Appearance | Mouse | Focus | Modes | Notice | Clipboard;
export declare function encodeTerminal(m: TerminalMessage): Uint8Array;
/** Exactly `THEME_LEN` colours, each at most 0xFFFFFF. */
export declare function themeValue(raw: Uint8Array): number[];
/** Exactly 2 values, each 1–`MAX_CELL_PX`. */
export declare function cellPxValue(raw: Uint8Array): [number, number];
/** A `Notice`'s fields; the input channel's `Notice` shares them. */
export declare function writeNotice(w: MessageWriter, m: Omit<Notice, 'type'>): void;
export declare function readNotice(fields: Iterable<[number, Uint8Array]>): Notice;
export declare function decodeTerminal(payload: Uint8Array): TerminalMessage;

// src/swp/message.d.ts
/** A string's length in UTF-8 bytes, without encoding it (a lone surrogate is U+FFFD's 3). */
export declare function utf8Length(s: string): number;
export declare class MessageWriter {
    #private;
    constructor(msgType: number);
    field(tag: number, value: Uint8Array): this;
    uint(tag: number, value: number): this;
    /** A sint: a signed integer, zigzag-encoded into one varint. */
    sint(tag: number, value: number): this;
    uints(tag: number, values: readonly number[]): this;
    string(tag: number, value: string): this;
    /** A strings: each string's varint byte length, then its UTF-8. */
    strings(tag: number, values: readonly string[]): this;
    bytes(tag: number, value: Uint8Array): this;
    bool(tag: number, value: boolean): this;
    finish(): Uint8Array;
}
/** Splits a payload into its message type and its raw fields, in wire order. */
export declare function readMessage(payload: Uint8Array): [msgType: number, fields: Iterable<[tag: number, value: Uint8Array]>];
/** Stores a known field's value, rejecting a duplicate before decoding the value. */
export declare function put<T>(slots: Map<number, T>, tag: number, raw: Uint8Array, decode: (raw: Uint8Array) => T): void;
/** Collects the known fields of a message, by tag, in one pass in wire order. */
export declare function collect(fields: Iterable<[number, Uint8Array]>, decoders: Record<number, (raw: Uint8Array) => unknown>): Map<number, unknown>;
export declare function required<T>(value: T | undefined): T;
/** A uint: one varint that fills the value exactly, in any valid form. */
export declare function uint(raw: Uint8Array): number;
/** A sint: a uint holding a zigzag-encoded signed integer (n ≥ 0 as 2n, n < 0 as −2n − 1). */
export declare function sint(raw: Uint8Array): number;
/** A uint decoder that takes `min`–`max` only. */
export declare function ranged(min: number, max: number): (raw: Uint8Array) => number;
/** A uints: zero or more concatenated varints that fill the value exactly. */
export declare function uints(raw: Uint8Array): number[];
export declare function string(raw: Uint8Array): string;
/**
 * A strings: zero or more strings, each a varint byte length and that many bytes of UTF-8, filling
 * the value exactly. Elements are checked in order: a length (or its varint) that runs past the
 * end is invalid_value, and bytes that aren't UTF-8 are invalid_utf8.
 */
export declare function strings(raw: Uint8Array): string[];
export declare function bytes(raw: Uint8Array): Uint8Array;
/** A byte string that mustn't be empty. */
export declare function nonEmptyBytes(raw: Uint8Array): Uint8Array;
/** `n` if it's within `min`–`max`. */
export declare function inRange(n: number, min: number, max: number): number;
/** A uint of at least 1. */
export declare const positive: (raw: Uint8Array) => number;
export declare function bool(raw: Uint8Array): boolean;

// src/audio/protocol.d.ts
/** Net worker → worklet, over the port the page hands both. */
export type ToWorklet = 
/** An attachment begins: everything starts again, with the transport's floor. A recording's
 * replay above 1× gives its `speed`: the frames are time-stretched to it (stretch.ts). */
{
    type: 'begin';
    floorMs: number;
    speed?: number;
}
/** A decoded frame: planar stereo, the left channel's 960 samples then the right's; `arrival` when the net worker
 * received it (its clock, ms); `recovered` when it was rebuilt from `red`. An AAC frame (AAC passthrough) is 1,024
 * samples a channel at `rate` (Windows' 44,100 Hz), which the worklet resamples to 48 kHz; without `rate`, 48 kHz. */
 | {
    type: 'frame';
    seq: number;
    samples: Float32Array;
    arrival: number;
    recovered: boolean;
    rate?: number;
}
/** A lost frame: `frameMs` (else 20 ms) of silence. */
 | {
    type: 'gap';
    seq: number;
    frameMs?: number;
}
/** The attachment ended: the buffer empties. */
 | {
    type: 'end';
};
/** Worklet → net worker: the buffer's depth, for the delay report, while it plays. */
export interface WorkletDepth {
    type: 'depth';
    ms: number;
    playing: boolean;
}
/** Page → worklet, over its node's port: the net worker's port. */
export interface WorkletPort {
    type: 'port';
    port: MessagePort;
}
/** What the worklet measures, for the test hook. */
export interface WorkletStats {
    played_ms: number;
    underruns: number;
    trimmed_ms: number;
    depth_ms: number;
    target_ms: number;
    freq_hz: number;
    peak: number;
}
/** Worklet → page, over its node's port. */
export type FromWorklet = {
    type: 'stats';
    stats: WorkletStats;
} | {
    type: 'onset';
};
/** What the net worker counts, for the page: since the attachment began. */
export interface NetAudioStats {
    /** Channel-7 messages received, those by datagram, and their bytes (whole, header included). */
    frames: number;
    /** Of `frames`, the `AacFrame`s (AAC passthrough). */
    aac: number;
    datagrams: number;
    bytes: number;
    decoded: number;
    recovered: number;
    lost: number;
    late: number;
    /** The last `AudioDelay` sent; null before one. */
    delay_ms: number | null;
}
/** The counts before an attachment's first frame. */
export declare function blankNetAudioStats(): NetAudioStats;

// src/net/transport.d.ts
import { type Frame } from '../swp/index.ts';
export type TransportName = 'wss' | 'webtransport';
/** `?transport=`: `auto` races; the others force one. */
export type TransportMode = 'auto' | TransportName;
/** How long WebTransport has before WSS starts too (transport.md §3). */
export declare const WSS_RACE_DELAY_MS = 250;
/** How long a connection to a session's node's own URL has before the
 * instance's (a ticket's `fallback_url`) is dialed too, over WSS. One that fails, as a name that
 * doesn't resolve does, falls back at once. */
export declare const FALLBACK_DELAY_MS = 3000;
/** The close code of a connection that ended with no close: a WebSocket's own. */
export declare const CLOSE_LOST = 1006;
/** `?transport=`'s value: anything but the two names means `auto`. */
export declare function transportMode(value: string | null): TransportMode;
/** How a connection ended: the close code and reason, a WebSocket's or a session's. */
export interface Closing {
    code: number;
    reason: string;
}
/** A connected transport. Frames that arrive before the connection sets `onframes` are kept, and
 * handed over, in order, as it is set. */
export interface Transport {
    readonly name: TransportName;
    /** The server's next frames. `bulk`: they came on a unidirectional stream, so their order
     * against the main stream's isn't known. */
    onframes: ((frames: Frame[], bulk: boolean) => void) | null;
    /** The server broke the framing or the mapping: a protocol error (4000). */
    onfault: ((detail: string) => void) | null;
    /** The transport reported an error; a close follows. */
    onerror: (() => void) | null;
    /** The connection ended, after every frame that came before. Called once. */
    onclose: ((closing: Closing) => void) | null;
    /** A datagram's frame: channel 7's, the one channel the server sends on them. */
    ondatagram: ((frame: Frame) => void) | null;
    /** Sends whole frames of a channel below 16, in the order of the calls. */
    send(bytes: Uint8Array<ArrayBuffer>): void;
    /** Sends one datagram: false over WSS, or for bytes over the session's limit, which
     * the caller then sends on the main stream. */
    sendDatagram(bytes: Uint8Array<ArrayBuffer>): boolean;
    /** Closes: a WebSocket's close frame, or the session's close. `onclose` follows. */
    close(code?: number, reason?: string): void;
}
/** A transport that is connecting. */
export interface Dialing {
    /** Resolves once it can carry frames; rejects if it can't connect. */
    ready: Promise<Transport>;
    /** Gives up: closes it, whether it is ready or not. Its promises are caught, so the page logs
     * nothing for it. (Chromium still reports the timeout of a QUIC handshake that got no answer,
     * four seconds on, though the session was closed: the page can't stop that.) */
    abort(): void;
}
/** How each transport is dialed, and the clock: the page's own, or a test's. */
export interface Dialers {
    /** `null` where there is no `WebTransport` constructor. */
    webtransport: ((hashes: string[]) => Dialing) | null;
    /** Whether `auto` races WebTransport (not in WebKit); default true. A forced mode ignores it. */
    autoWebTransport?: boolean;
    wss: () => Dialing;
    setTimeout: (run: () => void, ms: number) => unknown;
    clearTimeout: (timer: unknown) => void;
}
/** A connection attempt: its winner, and a way to give up. */
export interface Race {
    ready: Promise<Transport>;
    /** Closes whatever was started. `ready` never resolves after it. */
    cancel(): void;
    /** Whether its fallback carries the connection (`withFallback`), once `ready` resolves. */
    readonly fellBack?: boolean;
}
/**
 * `first`, a race to a session's node's own URL, and the fallback race
 * `fallback` makes (WSS to the instance's URL) once `first` fails or isn't ready within
 * `FALLBACK_DELAY_MS`. The first ready carries the connection, and the other is closed having
 * sent nothing, so the single-use ticket is spent once; it fails when both do.
 */
export declare function withFallback(first: Race, fallback: () => Race, clock: Pick<Dialers, 'setTimeout' | 'clearTimeout'>): Race;
/** Whether `connect` dials WSS alone for a ticket with these certificate `hashes`: `wss`, or
 * `auto` with no WebTransport to race (no hash to pin, no API, or WebKit). */
export declare function wssAlone(mode: TransportMode, hashes: string[], dialers: Dialers): boolean;
/** Connects by `mode`'s rule, with the ticket response's certificate `hashes`. */
export declare function connect(mode: TransportMode, hashes: string[], dialers: Dialers): Race;
/** A race of one transport already being dialed: a WSS connection dialed ahead of its ticket. */
export declare function alone(dialing: Dialing): Race;
/** A transport's frames until its connection takes them: the edge's early `Challenge` reaches a
 * transport dialed ahead of its ticket before any connection listens. Bounded: an edge sends
 * nothing else before `Hello`, so more than `EARLY_FRAMES` is a fault. */
export declare const EARLY_FRAMES = 4;
/** `url` with `challenge=early` in its query: the edge's `Challenge` ahead of `Hello` (README §7).
 * An edge that doesn't know the parameter ignores it, and sends its `Challenge` after `Hello`. */
export declare function askEarlyChallenge(url: string): string;
/** Cuts a stream's bytes, which come in pieces of any size, into frames. Each byte is copied
 * into its buffer once, however small the pieces. */
export declare class StreamFrames {
    #private;
    /** The frames that `chunk` completes. A frame's own fault throws a `DecodeError`. */
    push(chunk: Uint8Array): Frame[];
    /** Whether the stream stands between two frames: an end anywhere else is inside one. */
    get empty(): boolean;
}
/** A WebTransport session's datagrams: Chromium has `writable`, Safari 26.4 `createWritable()`
 * alone (browser-matrix.md). */
export interface DatagramsLike {
    readonly readable: ReadableStream<Uint8Array>;
    readonly writable?: WritableStream<Uint8Array>;
    createWritable?(): WritableStream<Uint8Array>;
    readonly maxDatagramSize?: number;
}
/** The parts of `WebTransport` this uses, so that a test can stand in for it. */
export interface WebTransportLike {
    readonly ready: Promise<unknown>;
    readonly datagrams: DatagramsLike;
    readonly closed: Promise<{
        closeCode?: number;
        reason?: string;
    }>;
    readonly incomingUnidirectionalStreams: ReadableStream<ReadableStream<Uint8Array>>;
    createBidirectionalStream(): Promise<{
        readable: ReadableStream<Uint8Array>;
        writable: WritableStream<Uint8Array>;
    }>;
    close(info?: {
        closeCode?: number;
        reason?: string;
    }): void;
}
export type WebTransportConstructor = new (url: string, options: {
    requireUnreliable: boolean;
    allowPooling: boolean;
    serverCertificateHashes: {
        algorithm: string;
        value: Uint8Array;
    }[];
}) => WebTransportLike;
/** Dials a WebTransport session at `url`, pinned to `hashes` (SHA-256, hex). It is ready when
 * `ready` resolves, the reliability check passes and the main stream is open. */
export declare function dialWebTransport(ctor: WebTransportConstructor, url: string, hashes: string[]): Dialing;
/** The datagrams' writer: `createWritable()` where it exists, else
 * `writable`; null where there is neither. */
export declare function datagramWriter(datagrams: DatagramsLike | undefined): WritableStreamDefaultWriter<Uint8Array> | null;
/** The largest datagram the page sends: 1,000 bytes, or the session's `maxDatagramSize` if that is
 * less. */
export declare function datagramLimit(datagrams: DatagramsLike): number;
/** Dials a WebSocket at `url`. It is ready when `open` fires. */
export declare function dialWebSocket(url: string): Dialing;
/** Whether a user agent is WebKit's: Safari, or any browser on iOS and iPadOS (Chrome there says
 * `CriOS`). Chromium's (Chrome, Edge, Opera…) say `AppleWebKit` too, and `Chrome/`. */
export declare function isWebKit(userAgent: string): boolean;
/** The page's dialers: WSS at `wssUrl` (or WS, on plain `http://localhost`), and WebTransport at
 * the same host, port, path and query over `https://`, which the page's CSP allows
 * (`connect-src 'self'`). */
export declare function pageDialers(wssUrl: string): Dialers;

// src/swp/index.d.ts
export * from './audio.ts';
export * from './bytes.ts';
export * from './channel.ts';
export * from './clipboard.ts';
export * from './control.ts';
export * from './cursor.ts';
export * from './display.ts';
export * from './errors.ts';
export * from './feedback.ts';
export * from './files.ts';
export * from './frame.ts';
export * from './input.ts';
export * from './message.ts';
export * from './terminal.ts';
export * from './varint.ts';
export * from './video.ts';
/** The SWP versions this client speaks, lowest first. */
export declare const SUPPORTED_VERSIONS: readonly number[];

// src/swp/audio.d.ts
export declare const AudioMsgType: {
    readonly OpusFrame: 1;
    readonly AacFrame: 2;
};
/** The largest Opus packet (RFC 6716): `OpusFrame.opus` and `.red` are 1 to this many bytes. */
export declare const MAX_OPUS_PACKET = 1275;
/** The largest AAC access unit (6,144 bits a channel, two channels): `AacFrame.aac` is 1 to this many bytes. */
export declare const MAX_AAC_FRAME = 1536;
/** `AacFrame.config` is an AudioSpecificConfig of 2 to this many bytes. */
export declare const MAX_AAC_CONFIG = 16;
/** The largest channel-7 message a client reassembles. */
export declare const MAX_AUDIO_MESSAGE = 4096;
/** One 20 ms Opus frame of the session's sound, 48 kHz and two channels. */
export interface OpusFrame {
    type: 'OpusFrame';
    /** At least 1: one more for each 20 ms frame the gateway encodes, so a missing one is lost. */
    seq: number;
    /** One Opus packet, 1–1,275 bytes. */
    opus: Uint8Array;
    /** The packet of frame `seq − 1` (RED at distance 1), on datagrams only. */
    red?: Uint8Array;
}
/** One AAC-LC access unit of the session's sound, as the host sent it. */
export interface AacFrame {
    type: 'AacFrame';
    /** At least 1: numbered as `OpusFrame.seq`, on the same count. */
    seq: number;
    /** One raw access unit (no ADTS header), 1–1,536 bytes. */
    aac: Uint8Array;
    /** The stream's AudioSpecificConfig, 2–16 bytes: `AudioDecoder`'s description. */
    config: Uint8Array;
}
export type AudioMessage = OpusFrame | AacFrame;
export declare function encodeAudio(m: AudioMessage): Uint8Array;
export declare function decodeAudio(payload: Uint8Array): AudioMessage;

// src/swp/bytes.d.ts
export declare class ByteWriter {
    #private;
    get length(): number;
    byte(b: number): void;
    bytes(b: Uint8Array): void;
    finish(): Uint8Array<ArrayBuffer>;
}
export declare function toHex(bytes: Uint8Array): string;
export declare function fromHex(hex: string): Uint8Array;

// src/swp/channel.d.ts
import { type AudioMessage } from './audio.ts';
import { type ClipboardMessage } from './clipboard.ts';
import { type ControlMessage } from './control.ts';
import { type CursorMessage } from './cursor.ts';
import { type DisplayMessage } from './display.ts';
import { type FeedbackMessage } from './feedback.ts';
import { type InputMessage } from './input.ts';
import { type TerminalMessage } from './terminal.ts';
import { type VideoMessage } from './video.ts';
export declare const Channel: {
    readonly control: 0;
    readonly input: 1;
    readonly feedback: 2;
    readonly terminal: 3;
    readonly cursor: 4;
    readonly stills: 5;
    readonly clipboard: 6;
    readonly audio: 7;
};
/** Ids 8–15 are reserved; dynamic channels start here. */
export declare const FIRST_DYNAMIC_CHANNEL = 16;
/** `display/0`: the display channel of output 0, a desktop session's main channel. */
export declare const DISPLAY_CHANNEL = 16;
/** `video/0`: the gateway's video stream of a desktop session. Server → client only. */
export declare const VIDEO_CHANNEL = 17;
/** A decoded message, tagged with the channel registry that decoded it. */
export type ChannelMessage = {
    channel: typeof Channel.control;
    message: ControlMessage;
} | {
    channel: typeof Channel.input;
    message: InputMessage;
} | {
    channel: typeof Channel.feedback;
    message: FeedbackMessage;
} | {
    channel: typeof Channel.terminal;
    message: TerminalMessage;
} | {
    channel: typeof Channel.cursor;
    message: CursorMessage;
} | {
    channel: typeof Channel.clipboard;
    message: ClipboardMessage;
} | {
    channel: typeof DISPLAY_CHANNEL;
    message: DisplayMessage;
} | {
    channel: typeof VIDEO_CHANNEL;
    message: VideoMessage;
} | {
    channel: typeof Channel.audio;
    message: AudioMessage;
};
/**
 * Decodes a whole message received on `channel` with that channel's registry. A channel that
 * has no messages yet reports every message as `unknown_message_type`.
 */
export declare function decodeMessage(channel: number, payload: Uint8Array): ChannelMessage;
export declare function encodeMessage(m: ChannelMessage): Uint8Array;

// src/swp/clipboard.d.ts
export declare const ClipboardMsgType: {
    readonly Text: 1;
    readonly Rich: 2;
};
/** The most bytes of UTF-8 a `Text` carries, and a `Rich`'s text or HTML. */
export declare const MAX_CLIPBOARD_TEXT: number;
/** The most bytes of a `Rich`'s PNG image. */
export declare const MAX_CLIPBOARD_IMAGE: number;
/** The most bytes of a whole `Rich`: its three formats at their largest, and their headers. */
export declare const MAX_CLIPBOARD_RICH: number;
/** The eight bytes every PNG file starts with. */
export declare const PNG_SIGNATURE: Uint8Array<ArrayBuffer>;
/** Clipboard text: 1 to 1,048,576 bytes of UTF-8. */
export interface ClipboardText {
    type: 'Text';
    text: string;
}
/** One copy's every format. An absent format is left out, not `undefined`. */
export interface ClipboardRich {
    type: 'Rich';
    text?: string;
    html?: string;
    png?: Uint8Array;
}
export type ClipboardMessage = ClipboardText | ClipboardRich;
export declare function encodeClipboard(m: ClipboardMessage): Uint8Array;
/** Whether `data` starts with the PNG signature and holds more than it. */
export declare function isPng(data: Uint8Array): boolean;
export declare function decodeClipboard(payload: Uint8Array): ClipboardMessage;

// src/swp/control.d.ts
import { type FilesMessage } from './files.ts';
import { type VideoCodec } from './video.ts';
export declare const MsgType: {
    readonly FilesCopied: 21;
    readonly FilesGone: 22;
    readonly FilesWanted: 23;
    readonly TransferChanged: 24;
    readonly FilesChanged: 25;
    readonly FileNotice: 26;
    readonly Hello: 1;
    readonly Welcome: 2;
    readonly Ping: 3;
    readonly Pong: 4;
    readonly Error: 5;
    readonly Open: 6;
    readonly Opened: 7;
    readonly Close: 8;
    readonly Closed: 9;
    readonly Join: 10;
    readonly Joined: 11;
    readonly Resume: 12;
    readonly Resumed: 13;
    readonly Challenge: 14;
    readonly Proof: 15;
    readonly AuthPrompt: 16;
    readonly AuthAnswer: 17;
    readonly Lease: 18;
    readonly Watchers: 19;
    readonly Marks: 20;
};
export declare const MAX_USER_AGENT = 256;
/** The longest `Hello.ticket`, in bytes. */
export declare const MAX_TICKET = 4096;
/** `Challenge.nonce` and `Proof.signature` are exactly these lengths. */
export declare const NONCE_LEN = 32;
export declare const SIGNATURE_LEN = 64;
/** The largest `Open.cols` and `Open.rows`; both are at least 1. */
export declare const MAX_TERMINAL_SIZE = 1000;
/** The most prompts in an AuthPrompt, and answers in an AuthAnswer. */
export declare const MAX_AUTH_PROMPTS = 8;
/** The longest prompt and answer, in bytes. */
export declare const MAX_PROMPT_BYTES = 1024;
export declare const MAX_ANSWER_BYTES = 1024;
/** The longest AuthPrompt name and instruction, in bytes. */
export declare const MAX_AUTH_NAME_BYTES = 256;
export declare const MAX_AUTH_INSTRUCTION_BYTES = 4096;
export declare const CLOSE_REASONS: readonly ['exit', 'client_closed', 'adapter_failed', 'target_closed', 'signed_in_elsewhere', 'recording_failed', 'display_failed', 'display_lost', 'revoked', 'access_revoked', 'target_removed', 'ended_by_admin', 'store_lost', 'node_lost', 'error'];
export type CloseReason = (typeof CLOSE_REASONS)[number];
/** How a desktop session's picture reaches a viewer: `v` on channel 17, the
 * default, `rects` on channel 16, `passthrough`, the target's own display stream on
 * channel 16, decoded by the client: an `Open` of an rdp target only, or `stills`,
 * JPEGs on channel 17 at most twice a second: a `Join` or `Resume` only. */
export declare const EGRESSES: readonly ['v', 'rects', 'passthrough', 'stills'];
export type Egress = (typeof EGRESSES)[number];
export declare const ROLES: readonly ['controller', 'viewer'];
export type Role = (typeof ROLES)[number];
export declare const CLIENT_MODES: readonly ['desktop', 'basic', 'lite'];
export type ClientMode = (typeof CLIENT_MODES)[number];
/** The client's first message. Tags 10–15 are reserved for later capability reports. */
export interface Hello {
    type: 'Hello';
    versions: number[];
    client_mode: ClientMode;
    user_agent?: string;
    /** The ticket that authorizes the connection; the server refuses a Hello without one. */
    ticket?: string;
    /** The client answers each `VideoFrame` with a `VideoReceived`: the server's rate control may
     * wait for them from a V attachment's first access unit. Absent is false. */
    video_received?: boolean;
    /** The client draws a `VideoFrame`'s `coded` parts alone and takes `Exact` (README §6c): the
     * server may send a still screen's pixels as they are over the video. */
    exact?: boolean;
    /** The client takes `Screen` (README §6c): the server may send a desktop's first picture as it
     * is, ahead of its stream's key frame. */
    screen?: boolean;
    /** The client draws an `Exact` whose `zstd` is set: one zstd frame of the part's pixels. */
    exact_zstd?: boolean;
    /** The client unpacks a `Packed` that carries several display messages (its `count`), from a
     * stream whose window is up to 2 MiB. */
    packed_many?: boolean;
}
export interface Welcome {
    type: 'Welcome';
    version: number;
    connection_id: string;
    server_version: string;
    heartbeat_ms: number;
}
export interface Ping {
    type: 'Ping';
    nonce: number;
}
export interface Pong {
    type: 'Pong';
    nonce: number;
}
export interface ErrorMessage {
    type: 'Error';
    code: string;
    message?: string;
}
/** Opens a session. A failure gets `Error{code}`. */
export interface Open {
    type: 'Open';
    target: string;
    /** Optional at decode: a terminal target needs both, and a desktop target ignores
     * them. */
    cols?: number;
    rows?: number;
    /** The browser's theme, as `Appearance.theme`; the server's default without one. */
    theme?: number[];
    /** The cell size in device pixels, as `Appearance.cell_px`; 9 × 18 without one. */
    cell_px?: [number, number];
    /** How a desktop session's picture reaches this viewer; `v` without one. */
    egress?: Egress;
    /** The desktop the client asks for: [width, height], the width even, each
     * `MIN_DESKTOP_SIDE`–`MAX_DESKTOP_SIDE`. An rdp target asks its server for it. */
    size?: [number, number];
    /** The keyboard layout an rdp target connects with, one of `KEYBOARD_LAYOUTS`; US
     * without one. Terminal and vnc targets ignore it. */
    keyboard?: KeyboardLayoutId;
    /** This viewer plays Opus (`opus`), or AAC-LC as well (`aac`). An rdp session's
     * attachment with it gets the session's sound on channel 7; terminal and vnc sessions ignore it. */
    audio?: AudioCodec;
    /** The desktop scale factor in percent, `MIN_DESKTOP_SCALE`–`MAX_DESKTOP_SCALE`, for an
     * rdp desktop opened at `size`, which is then in device pixels. Other kinds ignore it. */
    scale?: number;
    /** This viewer takes channel 16's codec payloads packed, as `Packed` messages of one zstd
     * stream for the attachment (README §6b). Terminal sessions ignore it. */
    pack?: Pack;
    /** The codecs this viewer decodes the gateway's video with, in `VIDEO_CODECS`' order. A
     * desktop's V is one of them; a viewer that decodes none the server makes gets rects (an rdp
     * desktop refuses). Without it, `h264` alone. Terminal sessions ignore it. */
    video?: VideoCodec[];
}
/** How a viewer takes channel 16's codec payloads packed (`Open`, `Join` and `Resume`'s `pack`). */
export declare const PACKS: readonly ['zstd'];
export type Pack = (typeof PACKS)[number];
/** The audio a viewer plays (`Open`, `Join` and `Resume`'s `audio`): Opus, or `aac`, AAC-LC
 * passed through from the host as well as Opus. */
export declare const AUDIO_CODECS: readonly ['opus', 'aac'];
export type AudioCodec = (typeof AUDIO_CODECS)[number];
/** `Open.keyboard`'s ids, in the page's order. `web/packages/client/src/layouts.ts`
 * names them. */
export declare const KEYBOARD_LAYOUTS: readonly ['us', 'gb', 'de', 'fr', 'es', 'it', 'se', 'jp'];
export type KeyboardLayoutId = (typeof KEYBOARD_LAYOUTS)[number];
/** `Open.size`'s smallest side. */
export declare const MIN_DESKTOP_SIDE = 200;
/** `Open.size`'s largest side. */
export declare const MAX_DESKTOP_SIDE = 8192;
/** `Open.scale`'s and `Resize.scale`'s smallest value: RDP's `DesktopScaleFactor`, in
 * percent. */
export declare const MIN_DESKTOP_SCALE = 100;
/** `Open.scale`'s and `Resize.scale`'s largest value. */
export declare const MAX_DESKTOP_SCALE = 500;
/** The session is open on its main `channel` (3 for a terminal, 16 for a desktop); this connection
 * controls it, in viewer slot `viewer_id`. */
export interface Opened {
    type: 'Opened';
    session_id: string;
    channel: number;
    viewer_id: string;
}
export interface Close {
    type: 'Close';
}
/** The session has ended, and its channel is closed. */
export interface Closed {
    type: 'Closed';
    reason: CloseReason;
    exit_status?: number;
    exit_signal?: string;
}
/** Join a running session as a viewer. */
export interface Join {
    type: 'Join';
    session_id: string;
    egress?: Egress;
    /** As `Open.audio`. */
    audio?: AudioCodec;
    /** As `Open.pack`. */
    pack?: Pack;
    /** As `Open.video`: a watcher that decodes none of them gets rects, or stills of an rdp
     * desktop. */
    video?: VideoCodec[];
}
export interface Joined {
    type: 'Joined';
    session_id: string;
    channel: number;
    viewer_id: string;
    role: Role;
    /** The joined session's recording, when its id isn't `session_id` (a tty job's watch session,
     * joined by `HANDLE/JOB`): where its skipped lines are read. */
    recording?: string;
}
/** Reattach viewer slot `viewer_id` after a drop, from the last diff applied (0 if none). */
export interface Resume {
    type: 'Resume';
    session_id: string;
    viewer_id: string;
    last_seq: number;
    /** May change the slot's egress. */
    egress?: Egress;
    /**
     * How many messages of the session's display stream (channel 16, since its Epoch) the
     * client holds; sent only with `egress: 'passthrough'`. At least 1.
     */
    display_seq?: number;
    /** As `Open.audio`; it replaces the slot's. */
    audio?: AudioCodec;
    /** As `Open.pack`, for this attachment. */
    pack?: Pack;
    /** As `Join.video`. */
    video?: VideoCodec[];
}
export interface Resumed {
    type: 'Resumed';
    session_id: string;
    channel: number;
    role: Role;
    /** The attachment continues the display stream after this message (the Resume's). */
    display_seq?: number;
}
/** Server → client, after a Hello whose ticket passed: 32 bytes to sign. */
export interface Challenge {
    type: 'Challenge';
    nonce: Uint8Array;
}
/** Client → server: the ECDSA P-256 signature (r ‖ s, 64 bytes) over the PoP input. */
export interface Proof {
    type: 'Proof';
    signature: Uint8Array;
}
/**
 * Server → client: a round of the target's keyboard-interactive prompts, for the session's opener,
 * before Opened. `echo[i]` is 1 when prompt i's answer may be shown as it is typed, 0 when not.
 */
export interface AuthPrompt {
    type: 'AuthPrompt';
    round: number;
    prompts: string[];
    echo: number[];
    name?: string;
    instruction?: string;
}
/** Client → server: the answers to the last AuthPrompt, in order. Never log them. */
export interface AuthAnswer {
    type: 'AuthAnswer';
    round: number;
    answers: string[];
}
/** The input lease's states: the agent acts, no one does, or a person does. */
export declare const LEASE_STATES: readonly ['agent', 'paused', 'person'];
export type LeaseState = (typeof LEASE_STATES)[number];
/**
 * Server → client: a watched agent session's input lease, and this connection's role
 * under it.
 */
export interface Lease {
    type: 'Lease';
    state: LeaseState;
    role: Role;
    /** The agent's open request for a person, if any; with `reason`, or neither. */
    request?: RequestKind;
    reason?: string;
}
/** The kinds of an agent's request for a person: `Lease.request`. */
export declare const REQUEST_KINDS: readonly ['captcha', '2fa', 'login', 'approval', 'other'];
export type RequestKind = (typeof REQUEST_KINDS)[number];
/** An agent's open request for a person, as a `Lease` carries it. */
export interface LeaseRequest {
    kind: RequestKind;
    reason: string;
}
/** `m`'s request: its `request` and `reason`, or null when it has none. */
export declare function leaseRequest(m: Lease): LeaseRequest | null;
/** `Lease.reason`'s most bytes. */
export declare const MAX_REQUEST_REASON_BYTES = 500;
/** `Watchers.numbers`' most entries, and a name's most bytes. */
export declare const MAX_WATCHERS_LISTED = 64;
export declare const MAX_WATCHER_NAME_BYTES = 256;
/**
 * Server → client: the session's attached participants. `count` is all of them;
 * `numbers`, `names` and `roles` list up to 64, `you` among them.
 */
export interface Watchers {
    type: 'Watchers';
    count: number;
    numbers: number[];
    names: string[];
    roles: Role[];
    you: number;
}
/** What an agent's mark draws: a point's and a note's rect has no size. */
export declare const MARK_KINDS: readonly ['point', 'box', 'circle', 'note'];
export type MarkKind = (typeof MARK_KINDS)[number];
/** `Marks`' most marks. */
export declare const MAX_MARKS = 16;
/**
 * Server → client: every mark an agent draws over a watched desktop
 * now; none clears them. `rects` has four numbers a mark (x, y, width, height) on a `screen`-sized
 * desktop; `labels` and `texts` are empty for none (only a note has text). The agent's words:
 * untrusted, to show as text.
 */
export interface Marks {
    type: 'Marks';
    screen: number[];
    ids: number[];
    kinds: MarkKind[];
    rects: number[];
    labels: string[];
    texts: string[];
}
export type ControlMessage = Hello | Welcome | Ping | Pong | ErrorMessage | Open | Opened | Close | Closed | Join | Joined | Resume | Resumed | Challenge | Proof | AuthPrompt | AuthAnswer | Lease | Watchers | Marks | FilesMessage;
export declare function encodeControl(m: ControlMessage): Uint8Array;
/** `Open.scale` and `Resize.scale`: a *uint*, `MIN_DESKTOP_SCALE`–`MAX_DESKTOP_SCALE`. */
export declare const desktopScale: (raw: Uint8Array) => number;
export declare function decodeControl(payload: Uint8Array): ControlMessage;

// src/swp/files.d.ts
import { type MessageWriter, collect } from './message.ts';
export declare const FilesMsgType: {
    readonly FilesCopied: 21;
    readonly FilesGone: 22;
    readonly FilesWanted: 23;
    readonly TransferChanged: 24;
    readonly FilesChanged: 25;
    readonly FileNotice: 26;
};
/** Files copied on the target, or written to the session's drive, to download. */
export interface FilesCopied {
    type: 'FilesCopied';
    offer: string;
    /** `clipboard` or `drive`. */
    way: string;
    /** How many there are. */
    count: number;
    /** The first ones' names, 1–3. */
    names: string[];
    /** Their sizes in all, when the host says them. */
    bytes?: number;
}
/** `offer` can no longer be downloaded. */
export interface FilesGone {
    type: 'FilesGone';
    offer: string;
}
/** The remote reads this file of an upload: send its bytes from `offset` up to `until`, and drop
 * what was being sent of it from elsewhere. */
export interface FilesWanted {
    type: 'FilesWanted';
    transfer: string;
    file: number;
    offset: number;
    until: number;
}
/** Where a transfer stands. */
export interface TransferChanged {
    type: 'TransferChanged';
    transfer: string;
    state: string;
    bytes: number;
    size?: number;
    /** Why it failed. */
    code?: string;
}
/** What `GET files` answers changed: ask again. */
export interface FilesChanged {
    type: 'FilesChanged';
}
/** What the target's side of a way refused or put off, in words. */
export interface FileNotice {
    type: 'FileNotice';
    /** The file it is about, if it is about one. */
    name?: string;
    text: string;
}
export type FilesMessage = FilesCopied | FilesGone | FilesWanted | TransferChanged | FilesChanged | FileNotice;
export declare function writeFilesMessage(w: MessageWriter, m: FilesMessage): void;
/** The message of `type`, or null when it isn't one of these. */
export declare function readFilesMessage(type: number, fields: Parameters<typeof collect>[0]): FilesMessage | null;

// src/swp/video.d.ts
export declare const VideoMsgType: {
    readonly VideoConfig: 1;
    readonly VideoFrame: 2;
    readonly Still: 3;
    readonly Exact: 4;
    readonly Screen: 5;
};
/** The most tiles a `Screen` has. */
export declare const MAX_SCREEN_TILES = 4096;
/** The most rects a `VideoFrame.coded` names. */
export declare const MAX_CODED = 64;
/** The largest `VideoConfig.width` and `height`, as a display surface's. */
export declare const MAX_VIDEO_SIDE = 8192;
/** Starts a stream: the decoder's codec, the surface's size, and the picture's. */
export interface VideoConfig {
    type: 'VideoConfig';
    /** The WebCodecs codec string (`validCodec`): AV1's `av01.P.LLT.DD`, VP9's `vp09.PP.LL.DD`, or
     * H.264's `avc1.` and six lowercase hex digits. */
    codec: string;
    /** The desktop's surface size. */
    width: number;
    height: number;
    /** The decoded picture's size; its top-left picture_width × picture_height pixels are drawn
     * over the whole surface. */
    picture_width: number;
    picture_height: number;
    /** Tag 6: how the stream's YUV maps to RGB. Absent means `bt709-full`; a decoded
     * VideoConfig carries it only when it is another value, as the canonical encoding writes it. */
    color?: VideoColor;
}
/** A V stream's colour: `bt709-full` is `salsa encode`'s; `bt601-limited`
 * (matrix SMPTE 170M, limited range) is the GPU broker's, as NVENC converts RGB. */
export declare const VIDEO_COLORS: readonly ['bt709-full', 'bt601-limited'];
export type VideoColor = (typeof VIDEO_COLORS)[number];
/** One access unit of the config's codec (an AV1 temporal unit; an H.264 one in Annex B form). A
 * key frame is one a decoder can start at; `refine` is the same picture again at a higher
 * quality. */
export interface VideoFrame {
    type: 'VideoFrame';
    frame: number;
    key: boolean;
    refine: boolean;
    data: Uint8Array;
    /** A droppable access unit on a frame stream of its own (README §3a): the frame it follows,
     * which it is decoded right after or not at all. Absent on channel 17's own stream. */
    after?: number;
    /** The parts of the picture it codes, 1 to `MAX_CODED` rects of picture pixels (`[x, y, width,
     * height]`): everywhere else it decodes to what the access unit before it does, so a client
     * that drew that one draws these alone. Absent: the whole picture. */
    coded?: [number, number, number, number][];
}
/** A part of the desktop's picture as it is: a PNG of `width` × `height` at (`x`, `y`) of the
 * surface, drawn over the video's picture there. Sent to a client whose `Hello` said `exact`,
 * while the screen is still; a later VideoFrame draws over it where it is `coded`. */
export interface Exact {
    type: 'Exact';
    x: number;
    y: number;
    width: number;
    height: number;
    /** A PNG, non-empty; or, with `zstd`, one zstd frame of the part's pixels: `width` × `height`
     * × 4 bytes of R, G, B and 255, rows top to bottom (a `zstd-raw` payload). */
    data: Uint8Array;
    /** The part shows what the screen changed to (a small change sent as it is, with no
     * VideoFrame of it), not the stream's own picture made exact: drawing it presents a picture.
     * Present only when true. */
    fresh?: true;
    /** `data` is a zstd frame, not a PNG. Present only when true; sent only to a client whose
     * `Hello` said `exact_zstd`. */
    zstd?: true;
}
/** Why a still was sent. */
export declare const STILL_REASONS: readonly ['join', 'behind', 'stills', 'budget'];
export type StillReason = (typeof STILL_REASONS)[number];
/** A JPEG of the whole desktop, `width` × `height`, drawn over the whole surface. A still
 * ends the video stream: the next VideoFrame comes after a new VideoConfig. */
export interface Still {
    type: 'Still';
    /** The display frame it shows. */
    source: number;
    width: number;
    height: number;
    surface_width: number;
    surface_height: number;
    reason: StillReason;
    /** A JPEG, non-empty. */
    data: Uint8Array;
}
/** The desktop's whole picture as it is, ahead of its stream's first VideoFrame: the surface in
 * tiles, each one zstd frame of its pixels (the display channel's zstd-raw). Sent after a
 * VideoConfig to a client whose `Hello` said `screen`; the stream's key frame draws over it. */
export interface Screen {
    type: 'Screen';
    /** The surface's size: its VideoConfig's. */
    width: number;
    height: number;
    /** Each tile's x, y, width and height, inside the surface, and how many of `data`'s bytes are
     * its: 1 to MAX_SCREEN_TILES of them. */
    tiles: [number, number, number, number, number][];
    /** The tiles' zstd frames one after another, in their order. */
    data: Uint8Array;
}
export type VideoMessage = VideoConfig | VideoFrame | Still | Exact | Screen;
export declare function encodeVideo(m: VideoMessage): Uint8Array;
/** The codecs the gateway's video may be, as a viewer names what it decodes (`video` on `Open`,
 * `Join` and `Resume`), in the server's order of choice. */
export declare const VIDEO_CODECS: readonly ['av1', 'vp9', 'h264'];
export type VideoCodec = (typeof VIDEO_CODECS)[number];
/** A `video` field's names: each a codec's, in `VIDEO_CODECS`' order, none twice. */
export declare function validVideoCodecs(names: readonly string[]): names is VideoCodec[];
/** A `VideoConfig.codec`, as WebCodecs takes it: AV1's `av01.P.LLT.DD` (profile 0–2, the level's
 * index 00–31, tier `M` or `H`, bit depth 08, 10 or 12), VP9's `vp09.PP.LL.DD` (profile 00–03, a
 * two-digit level, the bit depth), or H.264's `avc1.` followed by exactly six lowercase hex
 * digits. */
export declare function validCodec(codec: string): boolean;
export declare function decodeVideo(payload: Uint8Array): VideoMessage;

// src/swp/cursor.d.ts
export declare const CursorMsgType: {
    readonly CursorShape: 1;
    readonly CursorPosition: 2;
    readonly Act: 3;
};
/** The largest cursor side, in pixels. */
export declare const MAX_CURSOR_SIDE = 256;
/** The largest CursorPosition coordinate, in desktop pixels. */
export declare const MAX_CURSOR_COORD = 8191;
/**
 * The pointer's shape. Either 0 × 0 with a 0 hotspot and no pixels (no cursor is shown), or both
 * sides 1–256 with the hotspot inside and width × height × 4 bytes of RGBA, rows top to bottom.
 */
export interface CursorShape {
    type: 'CursorShape';
    width: number;
    height: number;
    hot_x: number;
    hot_y: number;
    pixels: Uint8Array;
}
/** Where the pointer is, in desktop pixels, for viewers that don't drive it. */
export interface CursorPosition {
    type: 'CursorPosition';
    x: number;
    y: number;
}
export declare const ACT_KINDS: readonly ['click', 'down', 'up', 'drag', 'scroll', 'key', 'key_down', 'key_up', 'type', 'type_secret', 'target'];
export type ActKind = (typeof ACT_KINDS)[number];
/** What a watched agent just did, in desktop pixels; `target` is Follow
 * along's, where its next pointer action will act. Only `kind` is required: the rest are those its
 * kind has. `button` is `Pointer.buttons`' bit (1, 2, 4); `count` a click's count or the characters
 * a `type` typed (1–4,096, never the text); `path` a drag's points as x, y, x, y… (2–64 points);
 * `dx`, `dy` a scroll's notches (±8,191); `keys` a key or chord's name (`Ctrl+S`, 1–64 characters). */
export interface Act {
    type: 'Act';
    kind: ActKind;
    x?: number;
    y?: number;
    button?: number;
    count?: number;
    path?: number[];
    dx?: number;
    dy?: number;
    keys?: string;
}
export type CursorMessage = CursorShape | CursorPosition | Act;
export declare function encodeCursor(m: CursorMessage): Uint8Array;
export declare function decodeCursor(payload: Uint8Array): CursorMessage;
/** `payload` as the pointer's message it is (its position or its shape), decoded as
 * `decodeCursor` decodes one and refused as it refuses one, or `null` for an `Act`: for a reader
 * of the pointer alone, which needs no act's decoder (the page's player, playback.ts). */
export declare function decodePointer(payload: Uint8Array): CursorPosition | CursorShape | null;

// src/swp/display.d.ts
export declare const DisplayMsgType: {
    readonly Epoch: 1;
    readonly CreateSurface: 2;
    readonly Codec: 3;
    readonly SurfaceToSurface: 4;
    readonly FrameBegin: 5;
    readonly FrameEnd: 6;
    readonly Layout: 7;
    readonly DeleteSurface: 8;
    readonly MapSurfaceToOutput: 9;
    readonly SolidFill: 10;
    readonly SurfaceToCache: 11;
    readonly CacheToSurface: 12;
    readonly EvictCache: 13;
    readonly Packed: 14;
    readonly CodecPart: 15;
};
/** `Codec.codec` 1: one zstd frame of the rect's pixels, rows top to bottom, each R, G, B, A. */
export declare const CODEC_ZSTD_RAW = 1;
/** `Codec.codec` 2: width × height × 4 bytes, each B, G, R and an ignored byte. */
export declare const CODEC_UNCOMPRESSED = 2;
/** `Codec.codec` 3: one RDP 6.0 bitmap stream, as GFX's Planar carries it. */
export declare const CODEC_PLANAR = 3;
/** `Codec.codec` 4: one ClearCodec bitmap stream for the rect, as GFX carries it. */
export declare const CODEC_CLEARCODEC = 4;
/** `Codec.codec` 5: one RemoteFX Progressive bitmap stream; its rect is its whole surface. */
export declare const CODEC_PROGRESSIVE = 5;
/** `Codec.codec` 6: one Alpha bitmap stream. It carries opacity only: no pixel changes. */
export declare const CODEC_ALPHA = 6;
/** `Codec.codec` 7: one AVC420 bitmap stream (MS-RDPEGFX 2.2.4.4), with the gateway's SPS. */
export declare const CODEC_AVC420 = 7;
/** `Codec.codec` 8: one AVC444 bitmap stream (2.2.4.5): a main view and an auxiliary view. */
export declare const CODEC_AVC444 = 8;
/** `Codec.codec` 9: one AVC444v2 bitmap stream (2.2.4.6), laid out as AVC444's. */
export declare const CODEC_AVC444V2 = 9;
/** `Codec.codec` 10 (Legacy RDP hosts): one bitmap of a legacy host's Bitmap Update, with a 6-byte header.
 * Only `salsa frame` draws it: a legacy host's session is served as V. */
export declare const CODEC_BITMAP = 10;
/** `Codec.codec` 11 (RemoteFX and NSCodec): one RemoteFX message, as a legacy host's surface bits or GFX's CAVIDEO
 * carries it. Only `salsa frame` draws it: such a session is served as V. */
export declare const CODEC_REMOTEFX = 11;
/** `Codec.codec` 12 (RemoteFX and NSCodec): one NSCodec bitmap of a legacy host's surface bits, with a 4-byte header.
 * Only `salsa frame` draws it: such a session is served as V. */
export declare const CODEC_NSCODEC = 12;
/** `Codec.codec` 13 (Tight's JPEG): one JPEG image of exactly the rect's size (SOF0 to SOF2, 8 bits, 1 or 3
 * components), as a VNC server's Tight JPEG rect carries it, while a passthrough primary on the LAN watches. */
export declare const CODEC_JPEG = 13;
/** The largest surface side, and the largest rect side, in pixels. */
export declare const MAX_SIDE = 8192;
/** The largest x or y of a rect's or a point's top left. */
export declare const MAX_COORD: number;
/** The most values `SurfaceToSurface.points` and `CacheToSurface.points` hold: 256 points. */
export declare const MAX_POINT_VALUES = 512;
/** The most values `SolidFill.rects` holds: 256 rects. */
export declare const MAX_RECT_VALUES = 1024;
/** The largest cache slot (rule 7). */
export declare const MAX_CACHE_SLOT = 25600;
export declare const EPOCH_REASONS: readonly ['start', 'resize', 'refresh', 'reset'];
export type EpochReason = (typeof EPOCH_REASONS)[number];
/** Resets everything: surfaces and codec contexts. */
export interface Epoch {
    type: 'Epoch';
    epoch: number;
    reason: EpochReason;
}
/** Makes a surface, opaque black. */
export interface CreateSurface {
    type: 'CreateSurface';
    surface: number;
    width: number;
    height: number;
}
/** A codec payload for a rect of a surface. */
export interface Codec {
    type: 'Codec';
    surface: number;
    codec: number;
    x: number;
    y: number;
    width: number;
    height: number;
    payload: Uint8Array;
}
/** The first bytes of the next `Codec`'s payload (README §6b, rule 9): a payload over one message
 * goes as parts and then its `Codec`, which the display worker joins before the rules. */
export interface CodecPart {
    type: 'CodecPart';
    codec: number;
    payload: Uint8Array;
}
/** The most bytes a `Codec`'s payload holds once its parts are joined (rule 9): 16 MiB. */
export declare const MAX_JOINED: number;
/** Copies `rect` (x, y, width, height) of `source` to each point (x, y) of `destination`. */
export interface SurfaceToSurface {
    type: 'SurfaceToSurface';
    source: number;
    rect: [number, number, number, number];
    destination: number;
    points: number[];
}
export interface FrameBegin {
    type: 'FrameBegin';
    frame: number;
}
export interface FrameEnd {
    type: 'FrameEnd';
    frame: number;
}
/** Makes (or resizes) a layout epoch's output, opaque black. */
export interface Layout {
    type: 'Layout';
    width: number;
    height: number;
}
/** Removes a surface. */
export interface DeleteSurface {
    type: 'DeleteSurface';
    surface: number;
}
/** Places a surface's top left at (x, y) of the output. */
export interface MapSurfaceToOutput {
    type: 'MapSurfaceToOutput';
    surface: number;
    x: number;
    y: number;
}
/** Paints each rect (x, y, width, height) of the surface with the colour (R, G, B), opaque. */
export interface SolidFill {
    type: 'SolidFill';
    surface: number;
    color: Uint8Array;
    rects: number[];
}
/** Copies the rect's pixels into the cache slot. */
export interface SurfaceToCache {
    type: 'SurfaceToCache';
    surface: number;
    slot: number;
    rect: [number, number, number, number];
}
/** Copies the slot's bitmap to each point (x, y) of the surface. */
export interface CacheToSurface {
    type: 'CacheToSurface';
    slot: number;
    surface: number;
    points: number[];
}
/** Empties the cache slot. */
export interface EvictCache {
    type: 'EvictCache';
    slot: number;
}
/** One display message, packed (README §6b): the next bytes of the attachment's zstd stream,
 * which unpack to exactly one message. Only an attachment that asked for `pack` gets it; the
 * display worker unpacks it before anything else sees the stream. */
export interface Packed {
    type: 'Packed';
    data: Uint8Array;
    /** With it, `data` unpacks to that many messages (1–4096), none a `Packed`: each one's length,
     * a u32 little-endian, then its bytes. Only to a client whose `Hello` said `packed_many`. */
    count?: number;
}
export type DisplayMessage = Epoch | CreateSurface | Codec | SurfaceToSurface | FrameBegin | FrameEnd | Layout | DeleteSurface | MapSurfaceToOutput | SolidFill | SurfaceToCache | CacheToSurface | EvictCache | Packed | CodecPart;
export declare function encodeDisplay(m: DisplayMessage): Uint8Array;
/** A surface or rect side: 1–`MAX_SIDE`. */
export declare const surfaceSide: (raw: Uint8Array) => number;
/** The most display messages one `Packed` carries. */
export declare const MAX_PACKED = 4096;
/** `bytesIn` as a `Codec`, decoded as `decodeDisplay` decodes one (and refused as it refuses
 * one), or `null` for a message of another type: for a reader that looks at codecs alone, which
 * needs none of the other messages' decoders (the page's player, playback.ts). */
export declare function decodeCodec(bytesIn: Uint8Array): Codec | null;
export declare function decodeDisplay(bytesIn: Uint8Array): DisplayMessage;

// src/swp/feedback.d.ts
export declare const FeedbackMsgType: {
    readonly Presented: 1;
    readonly Received: 2;
    readonly Visibility: 3;
    readonly Lost: 4;
    readonly AudioDelay: 5;
    readonly VideoReceived: 6;
    readonly FollowAlong: 7;
    readonly VideoLate: 8;
};
/** `AudioDelay.ms`'s largest value. */
export declare const MAX_AUDIO_DELAY_MS = 2000;
/** The client has presented the frame that display `FrameEnd.frame` names (at least 1). */
export interface Presented {
    type: 'Presented';
    frame: number;
}
/**
 * Every message of the display frame that `FrameEnd.frame` names has arrived. Sent as
 * the FrameEnd arrives, or held back to go with that frame's Presented in one message.
 */
export interface Received {
    type: 'Received';
    frame: number;
    /** How long it was held back after the FrameEnd arrived, 1–`MAX_RECEIVED_HELD_MS`: the server
     * takes it off the time it came. */
    held_ms?: number;
}
/** `Received.held_ms`'s largest value: the most a page holds a `Received` back. */
export declare const MAX_RECEIVED_HELD_MS = 250;
export declare const VISIBILITY_STATES: readonly ['visible', 'hidden', 'away'];
export type VisibilityState = (typeof VISIBILITY_STATES)[number];
/** The page's visibility: visible, hidden, or away (hidden for its whole grace). */
export interface Visibility {
    type: 'Visibility';
    state: VisibilityState;
}
/** The page lost its picture (a reclaimed video decoder, or a lost WebGL context). */
export interface Lost {
    type: 'Lost';
}
/** How long a sample that reaches the page now waits before the speaker, 0–2,000 ms: the
 * jitter buffer's depth, the context's latency and half the smoothed round trip. */
export interface AudioDelay {
    type: 'AudioDelay';
    ms: number;
}
/** The V access unit that `VideoFrame.frame` names has arrived whole, at `at_us` µs on
 * the page's own clock (`performance.now()`'s): the server's rate control paces the native rung by
 * these arrivals. */
export interface VideoReceived {
    type: 'VideoReceived';
    frame: number;
    at_us: number;
}
/** Follow along: whether this watcher wants the agent slowed to a pace a
 * person can follow. Sent at each change, and after each resume while on. */
export interface FollowAlong {
    type: 'FollowAlong';
    on: boolean;
}
/** `VideoLate.ms`'s largest value. */
export declare const MAX_VIDEO_LATE_MS = 10000;
/** The V access unit that `VideoFrame.frame` names was shown `ms` (1–10,000) after it arrived,
 * and so has every one for a while: the decoder, or the page, doesn't keep up with the stream,
 * and the server makes fewer pictures a second for it. */
export interface VideoLate {
    type: 'VideoLate';
    frame: number;
    ms: number;
}
export type FeedbackMessage = Presented | Received | Visibility | Lost | AudioDelay | VideoReceived | FollowAlong | VideoLate;
export declare function encodeFeedback(m: FeedbackMessage): Uint8Array;
export declare function decodeFeedback(payload: Uint8Array): FeedbackMessage;

// src/swp/input.d.ts
import { type Notice } from './terminal.ts';
export declare const InputMsgType: {
    readonly Pointer: 1;
    readonly KeySym: 2;
    readonly Notice: 3;
    readonly Scancode: 4;
    readonly Sync: 5;
    readonly Resize: 6;
};
/** The largest pointer coordinate. */
export declare const MAX_POINTER_COORD = 8191;
/** `Pointer.buttons` bits: the buttons held. */
export declare const PointerButtons: {
    readonly left: 1;
    readonly middle: 2;
    readonly right: 4;
};
/** `Pointer.wheel`: one notch. */
export declare const Wheel: {
    readonly up: 1;
    readonly down: 2;
    readonly left: 3;
    readonly right: 4;
};
/** The largest X keysym: 29 bits. */
export declare const MAX_KEYSYM = 536870911;
/** The pointer, in surface pixels, with the buttons held and an optional wheel notch. */
export interface Pointer {
    type: 'Pointer';
    x: number;
    y: number;
    buttons: number;
    wheel?: number;
    /** At least 1: the browser numbers every Pointer of an attachment from 1. The edge
     * drops a motion datagram that isn't past every one it has passed on. */
    seq?: number;
    /** Tags 6 and 7, both or neither, each within ±`MAX_POINTER_COORD`: the page has locked the
     * pointer, which moved (dx, dy) desktop pixels since its last Pointer; (x, y) is where it draws
     * the cursor. A press, a release or a wheel notch under the lock carries (0, 0). */
    dx?: number;
    dy?: number;
}
export interface KeySym {
    type: 'KeySym';
    keysym: number;
    down: boolean;
    /** The set-1 scancode of the key that made it, from `KeyboardEvent.code`: a vnc server that
     * takes QEMU's Extended Key Event gets both. */
    code?: number;
}
/** A key as a PC/AT set-1 scancode: a make code 0x01–0x7F, or 0xE001–0xE07F for a key
 * with the 0xE0 prefix. */
export interface Scancode {
    type: 'Scancode';
    code: number;
    down: boolean;
}
/** Whether `code` is a `Scancode.code`. */
export declare function isScancode(code: number): boolean;
/** `Sync.locks` bits: each set when that lock is on. RDP's `TS_SYNC_EVENT` flags. */
export declare const Locks: {
    readonly scrollLock: 1;
    readonly numLock: 2;
    readonly capsLock: 4;
    readonly kanaLock: 8;
};
/** The lock states, client → server: `locks` 0–15. An rdp session sets its server's
 * lock states with it; a vnc session ignores it. */
export interface Sync {
    type: 'Sync';
    locks: number;
}
/** The desktop this attachment's page now wants, client → server, as `Open.size` and
 * `Open.scale` would ask for it: `width` even and `height`, each `MIN_DESKTOP_SIDE`–
 * `MAX_DESKTOP_SIDE`, and `scale` `MIN_DESKTOP_SCALE`–`MAX_DESKTOP_SCALE`, all required. */
export interface DesktopResize {
    type: 'Resize';
    width: number;
    height: number;
    scale: number;
}
export type InputMessage = Pointer | KeySym | Scancode | Notice | Sync | DesktopResize;
export declare function encodeInput(m: InputMessage): Uint8Array;
export declare function decodeInput(payload: Uint8Array): InputMessage;

// src/swp/errors.d.ts
export declare const DECODE_ERROR_CODES: readonly ['truncated', 'reserved_flags', 'frame_too_large', 'message_too_large', 'unknown_message_type', 'missing_field', 'duplicate_field', 'invalid_utf8', 'invalid_value'];
export type DecodeErrorCode = (typeof DECODE_ERROR_CODES)[number];
export declare class DecodeError extends Error {
    readonly code: DecodeErrorCode;
    constructor(code: DecodeErrorCode);
}

// src/swp/frame.d.ts
import { ByteWriter } from './bytes.ts';
/** Flag bit 0: the message continues in the next frame on the same channel. */
export declare const FLAG_MORE = 1;
/** Flag bits 1–7 are reserved and must be 0. */
export declare const RESERVED_FLAGS = 254;
export declare const MAX_FRAME_PAYLOAD = 65536;
export declare const MAX_MESSAGE_LEN: number;
export interface Frame {
    channel: number;
    flags: number;
    payload: Uint8Array;
}
export declare function encodeFrame(frame: Frame, out: ByteWriter): void;
/**
 * Decodes one frame at `offset`, returning it and the offset after it. Checks run in wire
 * order; `len` is checked against MAX_FRAME_PAYLOAD before any payload is read.
 */
export declare function decodeFrame(buf: Uint8Array, offset?: number): [frame: Frame, next: number];
/** Decodes a buffer that holds whole frames only, such as one WebSocket message. */
export declare function decodeFrames(buf: Uint8Array): Frame[];
/**
 * Encodes `payload` as one message on `channel`, split into frames of at most
 * MAX_FRAME_PAYLOAD bytes with MORE set on all but the last.
 */
export declare function encodeMessageFrames(channel: number, payload: Uint8Array, out?: ByteWriter): Uint8Array<ArrayBuffer>;
/** The bytes `encodeMessageFrames(channel, payload)` writes for a payload of `payloadLength`,
 * without writing them. */
export declare function encodedMessageLength(channel: number, payloadLength: number): number;
/** The largest datagram either side sends or takes, the frame's header included: Safari
 * hard-codes 1,024, and the session's own header comes on top. */
export declare const MAX_DATAGRAM = 1000;
/** One datagram: exactly one whole frame, flags 0, holding `payload` on `channel`. The caller
 * checks its length against its limit and sends it on the stream instead when it is over. */
export declare function encodeDatagram(channel: number, payload: Uint8Array): Uint8Array<ArrayBuffer>;
/** Why a datagram was refused: the receiver closes the connection with 4000. */
export declare class DatagramError extends Error {
}
/**
 * Decodes a datagram: exactly one whole frame, flags 0, of at most MAX_DATAGRAM bytes in all, with
 * nothing after it. Which channel and message it may hold is the receiver's rule.
 */
export declare function decodeDatagram(buf: Uint8Array): Frame;
/** Joins MORE frames into messages, one partial message per channel. */
export declare class Reassembler {
    #private;
    constructor(defaultLimit?: number);
    setLimit(channel: number, limit: number): void;
    limit(channel: number): number;
    /** Adds a frame. Returns the channel's whole message when this frame completes one. */
    push(frame: Frame): Uint8Array | null;
    isPartial(channel: number): boolean;
}

// src/swp/varint.d.ts
import { ByteWriter } from './bytes.ts';
export declare const MAX_VARINT: number;
export declare function varintLength(value: number): 1 | 2 | 4 | 8;
export declare function encodeVarint(value: number, out: ByteWriter): void;
/** Decodes one varint at `offset`, returning the value and the bytes it used. */
export declare function decodeVarint(buf: Uint8Array, offset?: number): [value: number, length: number];

// src/session.d.ts
import { type AssetUrls } from './assets.ts';
import type { FileMoves, FilesNotice } from './file-transfers.ts';
import { type PromptState, type Proxmox, type Redirect, type SessionState } from './net/protocol.ts';
import type { TicketSource } from './net/tickets.ts';
import { type WatchersDetail } from './watchers.ts';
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
    readonly prompts: readonly {
        readonly text: string;
        readonly echo: boolean;
    }[];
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
    readonly request: {
        readonly kind: LeaseRequestKind;
        readonly reason: string;
    } | null;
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
export declare const INTERNAL: unique symbol;
/** A state's lease, or null when it has had no `Lease`. */
export declare function leaseDetail(state: SessionState): LeaseDetail | null;
/** What `code` says; for a `certificate_mismatch`, the certificate the target presented (`detail`:
 * its SHA-256, which its connection's certificate pin would be); for a `target_unsupported`, why
 * (`detail`: `legacy` or `drawing`); and for a `target_unreachable`, why (`detail`: `waiting` or
 * `offline`). An RDS broker's redirect's word, and a Proxmox console's, say nothing more here: the `error` event
 * carries them (`redirect`, `proxmox`). Without the words (`WORDS`), the code alone. */
export declare function messageFor(code: string, detail?: string): string;
/** The `error` event's detail for a session that failed with `code`: what it says, and what the
 * server said of why, when it did: the certificate the target presented, why the target is
 * unsupported or can't be reached, an RDS broker's redirect's word, or a Proxmox console's. */
export declare function errorDetail(code: string, state: SessionState | undefined): ErrorDetail;
/** A terminal or a desktop session: the part they share. */
export declare abstract class SalsaSession<Size> extends EventTarget {
    #private;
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
    get escapeChord(): string;
    set escapeChord(chord: string);
    /**
     * Whether the host shows the session's container: false while it is hidden,
     * as a background tab's is. Default true. Live. A hidden session's lifecycle reads hidden
     * whatever the document's visibility is: a desktop presents nothing and tells the gateway
     * (`Visibility hidden`, then away after 60 s), and shown again presents at once. While its
     * container measures 0 × 0, a terminal proposes no size and an rdp desktop asks for none.
     */
    get visible(): boolean;
    set visible(visible: boolean);
    /** The session's status, its ids, its role, its transport and its error. */
    get status(): StatusDetail;
    /** Who is attached to this attachment, from its first `Watchers`; null before, or with none. */
    get watchers(): WatchersDetail | null;
    /** A watched agent session's lease, from its first `Lease`; null before, or for a session that
     * isn't a watch of an agent's. */
    get lease(): LeaseDetail | null;
    /** Closes the session: the status becomes `closed`, and the ticket source's request, if any, is
     * aborted. The workers stay for the next `open`. */
    close(): void;
    /** Answers a `prompt` round. */
    answer(round: number, answers: readonly string[]): void;
    /** Closes the session, ends its workers and removes its DOM. */
    dispose(): void;
    /** Moves the session's files with `moves`, a `FileMoves` of this session: it hears what the
     * server says of them here, and after a break asks how each transfer is. */
    useFiles(moves: FileMoves): void;
}
/** A prompt round as the `prompt` event carries it. */
export declare function promptDetail(p: PromptState): PromptDetail;

// src/assets.d.ts
/** The URLs of a session's assets, each on the document's origin under `base`. */
export interface AssetUrls {
    /** The directory they are under: the Trusted Types policy allows script URLs there only. */
    readonly base: string;
    readonly netWorker: string;
    readonly displayWorker: string;
    readonly codecWorker: string;
    readonly audioWorklet: string;
    readonly ghosttyWasm: string;
    readonly codecsWasm: string;
}
/** The fixed names of the package's `dist/` files. */
export declare const ASSET_NAMES: {
    readonly netWorker: 'net-worker.js';
    readonly displayWorker: 'display-worker.js';
    readonly codecWorker: 'codec-worker.js';
    readonly audioWorklet: 'audio-worklet.js';
    readonly ghosttyWasm: 'ghostty-vt.wasm';
    readonly codecsWasm: 'salsa_codecs_bg.wasm';
};
/** The assets under `base` (a URL, or a path resolved against the document's base URL), by their
 * fixed names; by default the directory this module was loaded from. */
export declare function assetUrls(base?: string | URL): AssetUrls;
/** `url`'s module, compiled once (CSP: `'wasm-unsafe-eval'`, and `connect-src` for the fetch). */
export declare function compiledWasm(url: string): Promise<WebAssembly.Module>;

// src/file-transfers.d.ts
/** How files move to and from a target: its folders, the remote clipboard, the Salsa drive of an
 * RDP session, or a one-time link opened on the remote computer. */
export type FileWay = 'folder' | 'clipboard' | 'drive' | 'link';
/** One way a session's files can move, as `GET files` says it. */
export interface FileWayOffer {
    readonly way: FileWay;
    readonly upload: boolean;
    readonly download: boolean;
    /** Whether it can be used now. */
    readonly ready: boolean;
    /** Why it can't: a code, else null. */
    readonly why_not?: string | null;
}
/** Files the remote computer has for the person: copied there, or saved on the Salsa drive. */
export interface FilesCopied {
    readonly offer: string;
    readonly way: FileWay;
    readonly count: number;
    /** The first few names. */
    readonly names: readonly string[];
    /** Their size in all, when the remote computer said it. */
    readonly bytes: number | null;
}
/** What a session can do with files. */
export interface FilesOffer {
    readonly ways: readonly FileWayOffer[];
    readonly copied: readonly FilesCopied[];
    /** The largest file the server takes, or null: any. */
    readonly max_bytes: number | null;
    /** The session's address that is good now (the link way), and who opened it; null: none. */
    readonly link: {
        readonly expires_at: string;
        readonly opened: {
            readonly at: string;
            readonly address: string;
            readonly by: 'browser' | 'command';
        } | null;
    } | null;
}
/** An address for the remote computer to open, which takes the session's files and gives its own. */
export interface SessionLink {
    readonly url: string;
    /** When it closes if nobody has opened it. */
    readonly expires_at: string;
    /** `self_signed`: the remote's browser warns of it, and shows `certificate_sha256`. */
    readonly certificate: 'trusted' | 'self_signed';
    readonly certificate_sha256: string | null;
}
export interface FolderEntry {
    readonly name: string;
    readonly kind: 'file' | 'folder' | 'other';
    readonly size: number | null;
    /** RFC 3339, when the target says it. */
    readonly modified_at: string | null;
    /** False for a name that isn't text: it only comes down inside its folder. */
    readonly usable: boolean;
}
/** A folder of the target, whole: folders first, then by name. */
export interface FolderListing {
    /** Its absolute path, `/` between its parts. */
    readonly path: string;
    /** The folder it is in, or null at the top. */
    readonly parent: string | null;
    readonly entries: readonly FolderEntry[];
    /** It has more than were read (`MOST_ENTRIES`). */
    readonly more: boolean;
}
/** A file to send, with the name it goes by: its path in the folder dropped or chosen with it. */
export interface PickedFile {
    readonly file: Blob;
    /** `/` between its parts: `photos/2026/a.jpg`. */
    readonly name: string;
}
/** What a person chose or dropped: its files, and the folders that hold none. */
export interface Picked {
    readonly files: readonly PickedFile[];
    readonly folders: readonly string[];
}
/**
 * Where a transfer is:
 * - `queued`: behind the others of this page;
 * - `waiting`: for the remote computer to read it (an offer), or for the browser to begin a download;
 * - `going`, `retrying` (the connection broke: it goes on by itself), `paused`;
 * - `stranded`: an upload of a page since reloaded, which needs its files chosen again (`give`);
 * - ended: `done`, `failed`, `cancelled`.
 */
export type FileMoveState = 'queued' | 'waiting' | 'going' | 'retrying' | 'paused' | 'stranded' | 'done' | 'failed' | 'cancelled';
/** A transfer, as the page shows it. */
export interface FileMove {
    /** The page's own number for it, from 1. */
    readonly id: number;
    readonly direction: 'upload' | 'download';
    readonly way: FileWay;
    /** The file's name, or the folder's; the first file's of several. */
    readonly name: string;
    /** How many files it has. */
    readonly count: number;
    /** The remote computer's offer a download is of; else null. */
    readonly offer: string | null;
    /** An upload's folder on the target, or where its one file is once done; else null. */
    readonly path: string | null;
    readonly state: FileMoveState;
    /** The bytes moved, and in all (null: not known). */
    readonly done: number;
    readonly total: number | null;
    /** Bytes a second of late, or null before it is known. */
    readonly rate: number | null;
    /** Seconds left at that rate, or null. */
    readonly left: number | null;
    /** Why it failed (`code`), with the server's words; else null. */
    readonly error: {
        readonly code: string;
        readonly message: string;
    } | null;
    /** The files of it that failed while the rest went on. */
    readonly failed: readonly {
        readonly name: string;
        readonly code: string;
        readonly message: string;
    }[];
}
/** What to do about a file that is there already. */
export type IfExists = 'replace' | 'keep_both' | 'fail';
export interface UploadOptions {
    /** `folder` by default. */
    readonly way?: FileWay;
    /** The folder way's folder on the target; empty or absent is the account's home. */
    readonly path?: string;
    /** `fail` by default. */
    readonly ifExists?: IfExists;
}
export interface DownloadOptions {
    readonly way?: FileWay;
    /** The folder way's files and folders; several come as one ZIP. */
    readonly paths?: readonly string[];
    /** The clipboard way's: `FilesCopied.offer`. */
    readonly offer?: string;
    /** What the row calls it until the server has named it. */
    readonly name?: string;
}
/** Where a session's files are in Salsa's API, and what a request there carries. `fresh` asks for
 * a new grant: the last was refused. */
export type FilesAccess = (session: string, signal: AbortSignal, fresh: boolean) => Promise<{
    readonly url: string;
    readonly authorization: string | null;
}>;
/** What the server tells a session's page of its files, over the session. */
export type FilesNotice = ({
    readonly type: 'copied';
} & FilesCopied) | {
    readonly type: 'gone';
    readonly offer: string;
} | {
    readonly type: 'wanted';
    readonly transfer: string;
    readonly file: number;
    readonly offset: number;
    readonly until: number;
} | {
    readonly type: 'changed';
    readonly transfer: string;
    readonly state: string;
    readonly bytes: number;
    readonly size: number | null;
}
/** What the session can do with files has changed. */
 | {
    readonly type: 'ways';
}
/** The remote computer was refused something, or it waits: of the file `name`, if about one. */
 | {
    readonly type: 'notice';
    readonly name: string | null;
    readonly text: string;
};
/** The speed of late, from how far something had got at each moment. */
export declare class Rate {
    #private;
    /** `done` bytes in all had moved at `at` (ms). */
    saw(at: number, done: number): void;
    /** Bytes a second, or null before half a second of it. */
    get value(): number | null;
    forget(): void;
}
/** How large the next part is, and whether it may go now. */
export declare class Pace {
    #private;
    /** The next part's size, of a transfer whose parts are at most `most`. */
    size(most: number): number;
    /** Whether another part may go beside what is on its way. */
    room(): boolean;
    sent(bytes: number): void;
    /** A part of `bytes` ended; whether the server took it. */
    ended(bytes: number, taken: boolean): void;
}
/** Whether a transfer in `state` has ended. */
export declare function ended(state: FileMoveState): boolean;
/** The way a person's files go best, of those `offer` has now: pasted where they want them on a
 * desktop that takes that, else into a folder, else through the Salsa drive or a link. */
export declare function bestWay(offer: FilesOffer, direction: 'upload' | 'download'): FileWay | null;
/** `FileMoves` events. */
export interface FileMovesEventMap {
    /** The list changed. */
    change: Event;
    /** What the remote computer has for the person changed. */
    copied: Event;
    /** What the session can do with files was read: `offered`. */
    ways: Event;
    /** The remote computer was refused something, or it waits: of the file `name`, if about one. */
    notice: CustomEvent<{
        readonly name: string | null;
        readonly text: string;
    }>;
}
/** The files of one session: what it can do, the target's folders, and the page's transfers. */
export declare class FileMoves extends EventTarget {
    #private;
    /** The session whose files these are. */
    readonly session: string;
    constructor(session: string, access: FilesAccess);
    addEventListener: <K extends keyof FileMovesEventMap>(type: K, listener: (event: FileMovesEventMap[K]) => void, options?: AddEventListenerOptions | boolean) => void;
    removeEventListener: <K extends keyof FileMovesEventMap>(type: K, listener: (event: FileMovesEventMap[K]) => void, options?: EventListenerOptions | boolean) => void;
    /** The page's transfers in this session, oldest first. */
    get list(): readonly FileMove[];
    /** What the remote computer has for the person, newest last. */
    get copied(): readonly FilesCopied[];
    /** What the session can do with files, as `offer()` last said; null before. */
    get offered(): FilesOffer | null;
    /** Whether leaving the page would lose something: an upload that hasn't ended. */
    get unfinished(): boolean;
    /** Which ways the session's files can move now. */
    offer(signal?: AbortSignal): Promise<FilesOffer>;
    /** The folder `path` of the target, or the account's home. */
    folder(path?: string, signal?: AbortSignal): Promise<FolderListing>;
    /** Makes the folder `path`, and those it is in. */
    makeFolder(path: string): Promise<string>;
    /** Sends what a person chose or dropped. */
    upload(picked: Picked, options?: UploadOptions): FileMove;
    /** Sends what was dropped, the best way the target has (`bestWay`), beside what is there already:
     * null when nothing was, or the target takes none. To be called in the `drop` event itself. */
    drop(data: DataTransfer): Promise<FileMove | null>;
    /** Asks for files of the target, and has the browser save them. */
    download(options: DownloadOptions): FileMove;
    /** Stops sending an upload until `resume`. */
    pause(id: number): void;
    /** Goes on with a paused upload, or tries again what failed: the whole transfer, or the files of
     * it that did. `ifExists` is what the person chose for those that were there already. */
    resume(id: number, ifExists?: IfExists): void;
    /** Ends a transfer: what has been sent of a file that isn't whole is removed there. */
    cancel(id: number): void;
    /** Takes an ended transfer off the list. */
    dismiss(id: number): void;
    /**
     * The uploads an earlier page left half sent in this session: each is on the list as `stranded`,
     * until `give` has its files again. How many there are.
     */
    recover(): Promise<number>;
    /** Goes on with a `stranded` upload, with its files chosen again: whether they are the same
     * (every file it still needs, by its name and size). */
    give(id: number, picked: Picked): boolean;
    /** What the server said over the session. */
    notice(n: FilesNotice): void;
    /** Says the person doesn't want what the remote computer has for them: a program there that waits
     * for it to be taken goes on. */
    decline(offer: string): Promise<void>;
    /** Makes the session's address, to open on the remote computer (the link way): the one before it
     * is closed. It is told once; `offer()` says whether it was opened. */
    openLink(): Promise<SessionLink>;
    /** Closes the session's address. */
    closeLink(): Promise<void>;
    /** The address this page made, while it is good; null before, and once it is closed. */
    get link(): SessionLink | null;
    /** The session is back after a break: what it said meanwhile is asked. */
    refresh(): void;
    /** Ends the engine: nothing is sent or told any more. What the browser is saving goes on. */
    close(): void;
}
/** The files of a file picker's list, or a folder picker's with their paths in it. */
export declare function pickedFiles(list: Iterable<File>): Picked;
/** The files and folders of a drop, its folders read to their ends. To be called in the `drop`
 * event itself: what was dropped is gone after it. */
export declare function droppedFiles(data: DataTransfer): Promise<Picked>;

// src/watchers.d.ts
import type { WatchersState } from './net/protocol.ts';
export interface WatchersParticipant {
    /** The participant's number in the session. */
    readonly number: number;
    readonly name: string;
    readonly role: 'controller' | 'viewer';
    /** This page's own attachment. */
    readonly you: boolean;
}
export interface WatchersDetail {
    /** Everyone attached, this page included: more than `participants` when the server lists fewer. */
    readonly count: number;
    readonly participants: readonly WatchersParticipant[];
    /** The names of those who started watching since the last `Watchers`: empty for the one that
     * came with the attachment. */
    readonly joined: readonly string[];
}
/** The names `next`, the attachment's newest `Watchers`, announces after `previous`, the one
 * before (none: undefined): none for one that came with the attachment; else each listed number
 * but `you` that `previous` didn't list, or every one but `you` when there was none. */
export declare function startedWatching(previous: WatchersState | undefined, next: WatchersState): string[];
/** `next` as the event's detail, after `previous`. */
export declare function watchersDetail(previous: WatchersState | undefined, next: WatchersState): WatchersDetail;

// src/escape.d.ts
/** The default chord. */
export declare const DEFAULT_ESCAPE_CHORD = "Ctrl+Alt+Shift+Enter";
/** A parsed escape chord. */
export interface EscapeChord {
    readonly ctrl: boolean;
    readonly alt: boolean;
    readonly shift: boolean;
    readonly meta: boolean;
    /** The key's `KeyboardEvent.code`. */
    readonly code: string;
}
/** What a key event carries that the match reads. */
export interface EscapeKeyLike {
    readonly code: string;
    readonly ctrlKey: boolean;
    readonly altKey: boolean;
    readonly shiftKey: boolean;
    readonly metaKey: boolean;
}
/** Whether `key` is a code a chord may end with. */
export declare function isChordKey(key: string): boolean;
/** Parses `text` by the grammar; a `RangeError` naming the grammar for anything else. */
export declare function parseEscapeChord(text: string): EscapeChord;
/** The default, parsed. */
export declare const DEFAULT_CHORD: EscapeChord;
/** Whether `e` is `chord`: its key by `code`, and each modifier held exactly when the chord names it. */
export declare function matchesChord(chord: EscapeChord, e: EscapeKeyLike): boolean;

// src/speech.d.ts
/** The longest clip, in milliseconds: a recording stops itself there, as Salsa's most allows. */
export declare const MAX_CLIP_MS = 120000;
export interface MicrophoneWords {
    /** The button's name while a press starts a recording, and while it stops one. */
    readonly speak: string;
    readonly stop: string;
    /** Why no words came: the browser may not use a microphone (or has none); nothing was heard. */
    readonly denied: string;
    readonly silent: string;
}
export interface MicrophoneOptions {
    /** The field the words go into. */
    readonly field: HTMLTextAreaElement | HTMLInputElement;
    /** The clip's words (`speech_transcribe`); a rejection's message is said. */
    readonly transcribe: (clip: Blob) => Promise<string>;
    readonly words: MicrophoneWords;
    /** Says why there are no words, by the field; null: nothing to say. */
    readonly say: (why: string | null) => void;
}
export interface Microphone {
    /** What a press of the button does: starts a recording, or stops the one going. */
    press(): void;
    /** Ends a recording going, and sends nothing (the field went away). */
    end(): void;
}
/** The level of a frame of samples (bytes about 128, as an `AnalyserNode` gives them): 0 for
 * silence, 1 for a loud voice. */
export declare function level(samples: Uint8Array): number;
/** `words` put after what `field` holds, a space between. */
export declare function joined(was: string, words: string): string;
/** Makes `button` the microphone of `options.field`: the host calls `press()` from its click. */
export declare function microphone(button: HTMLButtonElement, options: MicrophoneOptions): Microphone;
/** A frame's level from which it is voice. */
export declare const LOUD = 0.08;
/** How long a quiet ends an utterance; how much voice it needs to be one (less is a click). */
export declare const QUIET_MS = 800;
export declare const VOICED_MS = 250;
/** How long it listens with nothing said (nor spoken by the page) before it stops by itself. */
export declare const SILENT_MS = 180000;
/** An utterance being heard: when its voice began and was last heard, and how much there was. */
export interface Utterance {
    readonly first: number;
    readonly last: number;
    readonly voiced: number;
}
/** The utterance after a frame (`loud` or not, at `now`): and whether one ended, to be sent or
 * dropped (too little voice). One as long as the longest clip ends there, and is sent. */
export declare function hear(u: Utterance | null, loud: boolean, now: number): [Utterance | null, 'send' | 'drop' | null];
export interface ListenOptions {
    /** A clip's words (`speech_transcribe`); a rejection's message goes to `trouble`. */
    readonly transcribe: (clip: Blob) => Promise<string>;
    /** An utterance's words, in the order said (none for an utterance with no words). */
    readonly heard: (words: string) => void;
    /** Whether the page's own voice speaks: it isn't heard. */
    readonly speaking: () => boolean;
    readonly trouble: (why: string) => void;
    /** It stopped by itself: the browser may not use a microphone, or nothing was said for SILENT_MS. */
    readonly stopped: (why: 'denied' | 'silent') => void;
}
/** Listens until `end()` is called, or it stops by itself. */
export declare function listen(options: ListenOptions): {
    end(): void;
};

// src/workers.d.ts
/** What `prepareSessions()` prepares for. */
export interface PrepareOptions {
    /** Where the sessions' files are, as `SessionOptions.assets` (default: the directory of
     * `salsa-client.js`). */
    readonly assets?: string | URL;
    /** The kinds of session to prepare for (default: both). */
    readonly kinds?: readonly ('terminal' | 'desktop')[];
}
/**
 * Prepares the page for the sessions it may open, so that the next one reaches its first picture
 * sooner: while the page is idle, it starts the workers a session would start (a terminal's, and
 * a desktop's) and compiles their WebAssembly, and it keeps one of each ready from then on, for as
 * long as the page lives. It costs the page those idle workers' memory (a few MB each). Sessions
 * made with the same `assets` take them. Call it once, when a session is likely; it is safe to
 * call again, and does nothing where workers can't be made.
 */
export declare function prepareSessions(options?: PrepareOptions): void;

// src/trusted-types.d.ts
/** The path an assets base names, ending in `/`; throws if it isn't on `origin`. */
export declare function assetsPath(base: string | URL, origin: string): string;
/** The URL `url` resolves to against `origin`, if it is on that origin under the assets base
 * `base` (a path or URL, default Salsa's page's `/assets/`); throws otherwise. */
export declare function assetScriptUrl(url: string, origin: string, base?: string | URL): string;
/** The URL `path` resolves to against `origin`, if it is a path on that origin with no query or
 * fragment; throws otherwise. */
export declare function exactUrl(path: string, origin: string): string;
/**
 * A script URL for exactly `path` on the page's origin (the app's service worker): a
 * TrustedScriptURL from the `salsa` policy, which allows that URL from then on, or the URL itself
 * where the browser has no Trusted Types.
 */
export declare function exactScriptUrl(path: string): string | URL;
/**
 * A script URL for a sink such as `new Worker(…)`: a TrustedScriptURL from the `salsa` policy, or,
 * where the browser has no Trusted Types, the checked URL itself. `base` is the assets base the
 * URL must be under. Throws a TypeError for any other URL, and whatever `createPolicy` throws
 * where the page's CSP doesn't allow the policy.
 */
export declare function scriptUrl(url: string, base?: string | URL): string | URL;

// src/terminal-session.d.ts
import { type TerminalGap } from './gaps.ts';
import { SalsaSession, type SessionEventMap, type SessionOptions, type TerminalSize } from './session.ts';
import type { TerminalTheme } from './terminal-theme.ts';
/** A terminal session's options: a session's, and its colours. */
export interface TerminalSessionOptions extends SessionOptions {
    /** The terminal's colours, which the gateway also answers a program's colour queries from; by
     * default Salsa's. `setTheme()` changes them. */
    readonly theme?: TerminalTheme;
}
/** A key's timings (the test hook's `t3()`): a predicted key's, or the echo of one sent
 * without a number (echo-watch.ts), which has no `seq` and is never shown. */
export interface T3Key {
    seq?: number;
    key_ms: number;
    shown_ms?: number;
    frame_ms?: number;
    frames?: number;
    echo_ms?: number;
    echo_frame_ms?: number;
}
/** An animation frame that drew a diff: when, and whether a cell showed something. */
export interface TerminalPaint {
    at: number;
    non_blank: boolean;
}
export type { TerminalGap } from './gaps.ts';
/** A click on a skipped-lines marker: the session's recording, and the gap
 * the marker stands for; `first` null when it matches no gap the session received. */
export interface GapDetail {
    readonly recording: string;
    readonly first: number | null;
    readonly count: number;
}
/** A terminal session's events: a session's, and a click on a skipped-lines marker. */
export interface TerminalEventMap extends SessionEventMap<TerminalSize> {
    gap: CustomEvent<GapDetail>;
}
/** The terminal's buffer: its scrollback's lines, oldest first, then its screen's rows. */
export interface TerminalBuffer {
    readonly length: number;
    line(i: number): string;
}
export declare class TerminalSession extends SalsaSession<TerminalSize> {
    #private;
    constructor(container: HTMLElement, options: TerminalSessionOptions);
    /** The terminal's columns and rows, once it has a geometry. */
    get size(): TerminalSize | null;
    /** Opens `target`: asks the ticket source, connects and sends `Open`, sized to the container. */
    open(target: string): void;
    /** Joins the session `session` as a viewer. */
    join(session: string): void;
    /** Gives the keyboard to the terminal; before it is made, as it is made, unless the focus has
     * moved meanwhile. */
    focus(): void;
    /** Sends one chord as a `Key`, while the session is open and this is its controller. */
    sendKeys(chord: string): void;
    /** Pastes `text`, as a paste into the terminal does. */
    paste(text: string): void;
    /** Puts `element` (default: the container) in full screen, with the keyboard locked where the
     * browser allows it. Rejects when the browser refuses. The escape chord ends it. */
    fullscreen(element?: Element): Promise<void>;
    addEventListener<K extends keyof TerminalEventMap>(type: K, listener: (this: TerminalSession, ev: TerminalEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
    addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void;
    removeEventListener<K extends keyof TerminalEventMap>(type: K, listener: (this: TerminalSession, ev: TerminalEventMap[K]) => unknown, options?: boolean | EventListenerOptions): void;
    removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void;
    /** The gaps the session received, oldest first: the lines its `--- N lines skipped ---`
     * markers stand for. */
    get gaps(): readonly TerminalGap[];
    /**
     * Scrolls the terminal so that the marker of `gaps[index]` shows, near the middle, and answers
     * the middle of its line in client coordinates; null when that marker isn't in the terminal's
     * buffer (it scrolled out of the scrollback, or the terminal has gone).
     */
    revealGap(index: number): {
        readonly x: number;
        readonly y: number;
    } | null;
    /**
     * Changes the terminal's colours: those of a terminal
     * already shown at once, its scrollback too, and the gateway's, which draws the screen's
     * default colours and answers a program's colour queries (OSC 4/10/11/12) from them. As the
     * option `theme`: one left out, or not an opaque colour, is Salsa's (with a warning).
     */
    setTheme(theme?: TerminalTheme): void;
    /**
     * Screen-reader mode: a visually hidden mirror of the rows and a live region
     * that announces new output, inside the container. Default false. Live.
     */
    get screenReader(): boolean;
    set screenReader(on: boolean);
}

// src/gaps.d.ts
/** A gap in the session's output: the session's lines `[first, first + count)` were skipped. */
export interface TerminalGap {
    readonly first: number;
    readonly count: number;
}
/** A terminal's buffer: the scrollback's lines, oldest first, then the screen's rows. */
export interface BufferLines {
    readonly length: number;
    /** Line `i`'s text, right-trimmed. */
    line(i: number): string;
}
/** N, if `text` is exactly a gap marker: `--- N lines skipped ---`, or `--- 1 line skipped ---`. */
export declare function markerCount(text: string): number | null;
/** The gap that marker line `i` stands for: the k-th marker from the bottom of the buffer stands
 * for the k-th newest gap, when their counts agree. `undefined` if `i` isn't a marker; `null` if
 * it matches no gap the session received. */
export declare function gapAt(buffer: BufferLines, gaps: readonly TerminalGap[], i: number): TerminalGap | null | undefined;
/** The buffer line of the k-th newest marker (0 the newest), or null. */
export declare function markerLine(buffer: BufferLines, k: number): number | null;

// src/terminal-theme.d.ts
/** A terminal's colours, each a CSS colour in any syntax the browser's canvas takes (`#0b1020`,
 * `rebeccapurple`, `rgb(…)`, `oklch(…)`, `color(display-p3 …)`, `color-mix(…)`), drawn in sRGB: the
 * default colours, the cursor's, and the 16 of the palette. One left out is Salsa's default; one
 * that isn't an opaque colour, or that means a colour only on an element (`currentcolor`,
 * `light-dark(…)`: `@salsa/elements` resolves those on the element), is Salsa's default with a
 * console warning that names it. */
export interface TerminalTheme {
    readonly foreground?: string;
    readonly background?: string;
    readonly cursor?: string;
    readonly black?: string;
    readonly red?: string;
    readonly green?: string;
    readonly yellow?: string;
    readonly blue?: string;
    readonly magenta?: string;
    readonly cyan?: string;
    readonly white?: string;
    readonly brightBlack?: string;
    readonly brightRed?: string;
    readonly brightGreen?: string;
    readonly brightYellow?: string;
    readonly brightBlue?: string;
    readonly brightMagenta?: string;
    readonly brightCyan?: string;
    readonly brightWhite?: string;
}

// src/desktop-session.d.ts
import { type ClipboardFormats } from './clipboard.ts';
import { type FileMoves } from './file-transfers.ts';
import type { FromDisplay } from './display/protocol.ts';
import { type LayoutSetting } from './keyboard.ts';
import { type DesktopSize, SalsaSession, type SessionEventMap, type SessionOptions } from './session.ts';
import { type KeyboardLayoutId } from './swp/index.ts';
/** `zoom`'s values. */
export type DesktopZoom = 'fit' | '100%';
/** `fullscreen()`'s options. */
export interface DesktopFullscreenOptions {
    /** A click on the desktop locks the pointer to it while the full screen lasts (design §9). */
    pointerLock?: boolean;
}
/** The egress a desktop asks for: `auto` (the default) lets the library
 * choose (V, rects where the browser decodes none of the gateway's video codecs, passthrough for an rdp open in desktop
 * mode); `v`, `rects` (lossless) and `passthrough` are asked for as given, and `stills` asks a join
 * for stills (an open sends V). */
export type DesktopEgress = 'auto' | 'v' | 'rects' | 'passthrough' | 'stills';
/** A desktop session's options: a session's, and the egress it asks for. */
export interface DesktopSessionOptions extends SessionOptions {
    /** Default `auto`; another value reads as `auto`. */
    readonly egress?: DesktopEgress;
}
/** `keyboardLayout`'s values: `auto`, `translated`, or a layout. */
export type KeyboardLayoutSetting = 'auto' | 'translated' | KeyboardLayoutId;
/** What a desktop shows of itself: the `details` event and property. */
export interface DesktopDetails {
    /** How its picture comes; null before the first picture. */
    readonly egress: 'v' | 'rects' | 'passthrough' | 'stills' | null;
    /** Why V's newest picture is a still. */
    readonly still: 'budget' | 'behind' | null;
    /** The surface's size from the attachment's first present; `scale` is what this session asked for,
     * 100 when it asked for none (a vnc desktop, or a join). */
    readonly display: {
        readonly width: number;
        readonly height: number;
        readonly scale: number;
    } | null;
    /** An rdp desktop this session opened: its keyboard's mode and layout; null otherwise. */
    readonly keyboard: {
        readonly mode: 'physical' | 'translated';
        readonly layout: KeyboardLayoutId | null;
    } | null;
    readonly sound: 'none' | 'suspended' | 'muted' | 'playing';
}
/** The events a desktop session dispatches: a session's, and `details`. */
export interface DesktopEventMap extends SessionEventMap<DesktopSize> {
    /** A member of `details` changed (not at every present). */
    details: CustomEvent<DesktopDetails>;
}
/** The keyboard's settings: the layout (`auto`, `translated` or one), and Cmd as Ctrl. */
export interface KeyboardSettings {
    layout: LayoutSetting;
    cmdCtrl: boolean;
}
/** What the desktop player (player/recording-player.ts) takes of the display worker. */
export interface DesktopPlayerLink {
    /** Whether it took `m`. */
    take(m: FromDisplay): boolean;
    /** The page was hidden. */
    hidden(): void;
    stats(): {
        frames: number;
    };
}
/** What desktop mode needs, as the display worker and the codec probe report it. */
export interface DesktopModeState {
    wasm: boolean;
    webgl2: boolean;
    h264: boolean;
    pool: number;
    renderer: string | null;
}
export declare class DesktopSession extends SalsaSession<DesktopSize> {
    #private;
    constructor(container: HTMLElement, options: DesktopSessionOptions);
    /** The desktop's size in desktop pixels, once it has presented. */
    get size(): DesktopSize | null;
    /** Opens `target`. `protocol` says what it is: `vnc` (the default) asks for the container's size
     * in CSS pixels once open and follows it, where the server can resize; `rdp` asks for the
     * container's size in device pixels and follows it, with the keyboard's layout and the sound. */
    open(target: string, protocol?: 'vnc' | 'rdp'): void;
    /** Joins the session `session` as a viewer. */
    join(session: string): void;
    /** Gives the keyboard to the desktop's text field. */
    focus(): void;
    /** Presses the chord's modifiers and key, then releases them in reverse, in the session's key
     * mode, while the session is open and this is its controller. */
    sendKeys(chord: string): void;
    /** Moves the session's files with `moves` (`SalsaSession.useFiles`). Where the desktop's clipboard
     * takes files, a paste of files copied on this computer puts them there first; and while files
     * of the page's are there, a paste leaves them there until this computer's clipboard has
     * something new. */
    useFiles(moves: FileMoves): void;
    /** Sends `text` as the desktop's clipboard, then its paste keys (Shift+Insert). */
    paste(text: string): void;
    /** Sends a clipboard's formats as the desktop's clipboard, then its paste keys (Shift+Insert):
     * its text, and its HTML and PNG (the rich clipboard), which an RDP desktop takes too. A
     * format that is empty, or an image that isn't a PNG, is left out; so is one over the wire's
     * limit, with a notice that names it, and the rest goes. */
    pasteFormats(formats: ClipboardFormats): void;
    /** Puts `element` (default: the container) in full screen, with the keyboard locked where the
     * browser allows it. Rejects when the browser refuses. With `pointerLock`, a click on the
     * desktop then locks the pointer to it, until Escape or the full screen's end (design §9): for
     * a program that takes the mouse, such as a game or a 3D view, which an rdp host that takes
     * relative input gets as relative motion. */
    fullscreen(element?: Element, options?: DesktopFullscreenOptions): Promise<void>;
    addEventListener<K extends keyof DesktopEventMap>(type: K, listener: (this: DesktopSession, ev: DesktopEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
    addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void;
    removeEventListener<K extends keyof DesktopEventMap>(type: K, listener: (this: DesktopSession, ev: DesktopEventMap[K]) => unknown, options?: boolean | EventListenerOptions): void;
    removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void;
    /**
     * The keyboard layout an rdp desktop opens with: `auto` (detect the browser's),
     * `translated`, or one of the layouts. Default `auto`. Read at each rdp open; another value is a
     * `RangeError`.
     */
    get keyboardLayout(): KeyboardLayoutSetting;
    set keyboardLayout(layout: KeyboardLayoutSetting);
    /** Whether Cmd acts as Ctrl. Default: on for an Apple platform. Live. */
    get cmdCtrl(): boolean;
    set cmdCtrl(on: boolean);
    /** Whether the desktop's sound is muted. Default false. Live. */
    get muted(): boolean;
    set muted(muted: boolean);
    /**
     * The desktop's zoom: `fit` (the default) shows a desktop larger than its box
     * scaled down to fit it whole, never scaled up; `100%` shows it one CSS pixel a desktop pixel
     * (one device pixel, for an rdp desktop this session sized), scrolling in the box. The pointer
     * lands on the desktop pixel under it at either. Live; another value is a `RangeError`.
     */
    get zoom(): DesktopZoom;
    set zoom(zoom: DesktopZoom);
    /**
     * Follow along: while it is on and this page watches an agent's desktop,
     * each of the agent's pointer actions that presses or scrolls shows its target first, and goes
     * 600 ms later, for every watcher. Default false. Live: it ends when this page leaves.
     */
    get followAlong(): boolean;
    set followAlong(on: boolean);
    /** What the desktop shows of itself: its egress, display, keyboard and sound. */
    get details(): DesktopDetails;
}

// src/display/protocol.d.ts
import type { CheckpointPicture, NoCheckpoint } from '../player/checkpoint.ts';
import type { Egress, StillReason, VideoColor } from '../swp/index.ts';
/** The net worker → the display worker, over the port the page gave them: a new desktop
 * attachment, each display-channel (16) and video-channel (17) message's payload, and the
 * attachment's end. The display channel's come as `messages`: the payloads one read of the link
 * gave, in order, each in its own buffer. */
export type FromNet = 
/** An attachment begins; one that `continues` the display stream keeps its state.
 * `passthrough`: it asked for passthrough, so a single-surface stream on channel 16 is a vnc
 * passthrough primary's (Tight's JPEG), not rects. */
{
    type: 'begin';
    continues?: boolean;
    stills?: boolean;
    passthrough?: boolean;
} | {
    type: 'messages';
    payloads: Uint8Array[];
}
/** A desktop was asked for with passthrough: its codecs' payloads are a sign-in away, and the
 * display worker warms the codecs meanwhile (`warm.ts`). */
 | {
    type: 'warm';
}
/** `at`: when it arrived, in ms of `performance.timeOrigin + performance.now()`, a clock the
 * two workers share. */
 | {
    type: 'video';
    payload: Uint8Array;
    at: number;
} | {
    type: 'end';
};
/** The display worker → the net worker, over the same port: the attachment's frame `frame` was
 * presented; or its V frame `frame` was shown `ms` after it arrived, as those before it for a
 * while (video.ts, `Lateness`). `attachment` counts the `begin`s each side has seen, so a present
 * of an attachment that has ended is never reported for the next. */
export type ToNet = {
    type: 'presented';
    frame: number;
    attachment: number;
} | {
    type: 'late';
    frame: number;
    ms: number;
    attachment: number;
};
/** The display worker → a Progressive pool worker. */
export type ToCodec = {
    type: 'module';
    module: WebAssembly.Module;
} | {
    type: 'epoch';
} | {
    type: 'begin';
} | {
    type: 'end';
} | {
    type: 'delete';
    surface: number;
} | {
    type: 'decode';
    id: number;
    surface: number;
    width: number;
    height: number;
    payload: Uint8Array;
};
/** A Progressive pool worker → the display worker: a part's packed tiles, or why it failed. */
export type FromCodec = {
    type: 'tiles';
    id: number;
    packed: Uint8Array;
} | {
    type: 'error';
    id: number;
    message: string;
};
/** What a passthrough attachment's display reports: the test hook's
 * `desktopStats().passthrough`. */
export interface PassthroughStats {
    frames: number;
    pool: number;
    output: [number, number] | null;
    codecs: Record<string, number>;
    frame_ms: {
        n: number;
        p50: number | null;
        p95: number | null;
    };
    renderer: string | null;
    /** Frames applied and never drawn, since a later one was waiting (fast-forward). */
    skipped: number;
    /** The H.264 decoders open now, and since the attachment's start the views decoded
     * (main and auxiliary), the most views a decoder held when a message's first chunk went, each
     * view's chunk-to-picture time, the newest configuration's codec and acceleration, and the
     * watchdog's firings. */
    h264: {
        decoders: number;
        views: number;
        main: number;
        aux: number;
        lag_max: number;
        decode_ms: {
            n: number;
            p50: number | null;
            p95: number | null;
        };
        codec: string | null;
        acceleration: 'prefer-hardware' | 'no-preference' | null;
        timeouts: number;
    };
    /** The display stream's messages held since its `Epoch`, and the attachments that
     * continued it after a resume. */
    displaySeq?: number;
    resumes?: number;
}
/** A replay's result: the composite's RGB SHA-256 after each FrameEnd, and why it
 * stopped early, if it did. With the `lastRgb` option, the last composite's RGB bytes,
 * rows top to bottom, base64; null without it, or when no frame ended. */
export interface ReplayResult {
    shas: string[];
    error: string | null;
    lastRgb: {
        width: number;
        height: number;
        rgb: string;
    } | null;
}
/** The test hook's replay options: `lastRgb` asks for the last composite's RGB. */
export interface ReplayOptions {
    lastRgb?: boolean;
}
/** The page → the display worker. */
export type ToDisplay = 
/** The desktop canvases, transferred once per page: the 2D one for V and rects, and the WebGL2
 * one for passthrough; the port to the net worker; and a port to each Progressive
 * pool worker. `compose` is `salsa.compose` in the page's storage (`gl` or `2d`),
 * which names the passthrough compositor whatever the browser's WebGL is (software-gl.ts). */
{
    type: 'init';
    canvas: OffscreenCanvas;
    gl: OffscreenCanvas;
    port: MessagePort;
    pool: MessagePort[];
    compose?: string | null;
}
/** The size the desktop about to be opened last had (surface-memory.ts): the 2D canvas takes
 * it while it has shown nothing, so that the page lays it out before the first picture. With
 * `gl`, the size a passthrough open asks its host for, which the passthrough canvas takes. */
 | {
    type: 'size';
    width: number;
    height: number;
    gl?: boolean;
}
/** The WASM codecs, compiled by the page once (null when they don't compile): for the display
 * worker and, through it, the pool. */
 | {
    type: 'codecs';
    module: WebAssembly.Module | null;
}
/** The test hook's replay of a `.swpd` file's messages, as an attachment of its own. */
 | {
    type: 'replay';
    id: number;
    swpd: Uint8Array;
    lastRgb: boolean;
}
/** The surface's SHA-256 (hex) of its RGB bytes and its size, as `answer` with this id: the
 * display model's over rects, the canvas's over V. */
 | {
    type: 'snapshot';
    id: number;
}
/** What the canvas shows, as `answer` with this id. */
 | {
    type: 'rgb';
    id: number;
}
/** A look at what the canvas shows, for the app's page: as `answer` with this id. */
 | {
    type: 'look';
    id: number;
    ask: LookAsk;
    asked: number;
}
/** Where the looks of a demonstration (those with `typed`) show what was typed in `fields`, as
 * `answer` with this id; null lets them go, and the next look begins another. */
 | {
    type: 'covers';
    id: number;
    fields: readonly number[] | null;
}
/** The page's lifecycle: whether pictures are drawn (off while hidden), draw the
 * current picture now (shown again), and close the video decoder (away). */
 | {
    type: 'presenting';
    on: boolean;
} | {
    type: 'presentNow';
} | {
    type: 'closeDecoder';
}
/** The test hook: the decoder reclaimed as Chromium does it, and the WebGL context
 * lost (and restored 200 ms later). */
 | {
    type: 'reclaimDecoder';
} | {
    type: 'loseGl';
}
/** The desktop player's attachment. Every path starts again and both
 * canvases go black; its presents go to the page alone. */
 | {
    type: 'playBegin';
}
/** Display payloads (a recording's `display` records), applied in order; transferred. */
 | {
    type: 'play';
    payloads: Uint8Array[];
}
/** Answered with `drained` once every payload sent before it is applied, passthrough's decodes
 * included. */
 | {
    type: 'drain';
    id: number;
}
/** A recording's display checkpoint, its body whole (player/checkpoint.ts), read and drawn here,
 * off the page's thread: answered with `checkpoint` with this id. Transferred. */
 | {
    type: 'checkpoint';
    id: number;
    body: Uint8Array;
};
/** A snapshot of the surface (the composite, over passthrough): null when there is none. */
export type Snapshot = {
    width: number;
    height: number;
    rgbSha256: string;
} | null;
/** The canvas's pixels: RGB bytes, rows top to bottom, base64; null before anything was drawn. */
export type CanvasRgb = {
    width: number;
    height: number;
    rgb: string;
} | null;
/** What a look is asked for: `fit`, the most the picture measures; `at`, a point to show the part
 * around; `typed`, how many characters were typed since the look before the typing began (`digit`: one, a digit); `goesOn`,
 * that more of it may come, so that the next look is compared with that same one; `field`, what its
 * covers are told by. */
export interface LookAsk {
    readonly fit: readonly [number, number];
    readonly at?: readonly [number, number] | undefined;
    readonly typed?: number | undefined;
    readonly digit?: boolean | undefined;
    readonly goesOn?: boolean | undefined;
    readonly field?: number | undefined;
}
/** What the canvas shows, as PNGs in base64: scaled down to fit (`scale`, each way), and the part
 * around the point; and whether the screen hid what was typed. */
export interface Look {
    readonly png: string;
    readonly scale: readonly [number, number];
    readonly part: string | null;
    readonly hid: boolean;
}
/** A part of a look's picture that shows what was typed in `field`. */
export interface Cover {
    readonly field: number;
    readonly x: number;
    readonly y: number;
    readonly width: number;
    readonly height: number;
}
/** The configured V stream, as the test hook reports it. */
export interface VideoStream {
    codec: string;
    width: number;
    height: number;
    pictureWidth: number;
    pictureHeight: number;
    acceleration: 'prefer-hardware' | 'no-preference';
    /** The colour the decoder was configured with, from the VideoConfig. */
    color: VideoColor;
}
/** The display worker → the page. `at` is `performance.timeOrigin + performance.now()`, so the
 * worker's and the page's times compare. */
export type FromDisplay = {
    type: 'epoch';
    epoch: number;
}
/** The surface's size: at a `CreateSurface`, and at a `VideoConfig`. */
 | {
    type: 'surface';
    width: number;
    height: number;
    gl?: boolean;
}
/** A picture went onto the canvas. `refine` and `key`: a V frame's flags (false over rects). */
 | {
    type: 'present';
    frame: number;
    at: number;
    refine: boolean;
    key: boolean;
}
/** The worker took a `presenting`, posted as it does: every `present` before this one
 * was decided before it, and every one after it, under it. */
 | {
    type: 'presenting';
    on: boolean;
}
/** The egress of the attachment's first present, and of any after it that changes it; `gl`:
 * its pictures are on the WebGL canvas (passthrough's layout), not the 2D one. */
 | {
    type: 'egress';
    egress: Egress;
    gl: boolean;
}
/** The rects path decoded a JPEG (Tight's, a vnc passthrough primary's). */
 | {
    type: 'jpeg';
}
/** A V stream's decoder is configured. */
 | {
    type: 'video';
    stream: VideoStream;
}
/** A still went onto the canvas; `width` × `height` is the image. Stills aren't presents. */
 | {
    type: 'still';
    source: number;
    reason: StillReason;
    at: number;
    width: number;
    height: number;
}
/** A still that didn't decode as an image, dropped. */
 | {
    type: 'stillFailed';
}
/** A `Screen` went onto the canvas: the desktop's first picture as it is, ahead of its
 * stream's key frame. It isn't a present. */
 | {
    type: 'screen';
    at: number;
}
/** A message broke a display or video rule: the page has the connection closed with 4000. */
 | {
    type: 'invalid';
    reason: string;
}
/** The answer to the ask with this id: a `snapshot`'s, an `rgb`'s, a `look`'s, a `covers`' or a `replay`'s. */
 | {
    type: 'answer';
    id: number;
    answer: Snapshot | CanvasRgb | Look | readonly Cover[][] | ReplayResult;
}
/** The WebGL2 context, made at `init`: whether there is one, and its renderer. */
 | {
    type: 'gl';
    webgl2: boolean;
    renderer: string | null;
}
/** The codecs module was instantiated (or not), and the pool's size. */
 | {
    type: 'codecs';
    wasm: boolean;
    pool: number;
}
/** A passthrough present's stats. */
 | {
    type: 'passthrough';
    stats: PassthroughStats | null;
}
/** Every payload `play` sent before the `drain` with this id is applied. */
 | {
    type: 'drained';
    id: number;
}
/** The checkpoint asked for with this id: its picture (whose pixels are transferred), or none,
 * or why its body is broken (`CheckpointError`'s message). */
 | {
    type: 'checkpoint';
    id: number;
    answer: CheckpointPicture | NoCheckpoint | {
        readonly error: string;
    };
}
/** The page lost its picture: a reclaimed decoder, or a lost WebGL context. */
 | {
    type: 'lost';
};

// src/player/checkpoint.d.ts
/** The record kind of a checkpoint's part. */
export declare const CHECKPOINT_KIND = 37;
/** A picture, RGBA, rows top to bottom: as an `ImageData`'s. */
export interface Rgba {
    readonly width: number;
    readonly height: number;
    readonly data: Uint8ClampedArray<ArrayBuffer>;
}
/** A checkpoint drawn: its time, and its picture. */
export interface CheckpointPicture {
    /** ms from the recording's start */
    readonly tMs: number;
    /** The time it was asked for: the checkpoint is the newest at or before it. */
    readonly atMs: number;
    readonly image: Rgba;
}
/** No checkpoint at or before `atMs`. */
export interface NoCheckpoint {
    readonly tMs: null;
    readonly atMs: number;
}
export declare class CheckpointError extends Error {
}
/** Reads a checkpoint's body whole: its picture, or none. Throws `CheckpointError` for a body that
 * breaks its layout. */
export declare function readCheckpoint(body: Uint8Array): CheckpointPicture | NoCheckpoint;
/**
 * The checkpoints a player has read: each answer, kept for the times it holds for. An answer for
 * `atMs` that is the checkpoint at `tMs` holds for any time from `tMs` to `atMs` (no checkpoint is
 * newer than `tMs` before `atMs`), and one that is none for any time to `atMs`.
 */
export declare class CheckpointCache {
    #private;
    constructor(max?: number);
    /** The kept answer that holds for `ms`, if any. */
    get(ms: number): CheckpointPicture | NoCheckpoint | undefined;
    /** Keeps `answer`, the least recently used going past the most. */
    keep(answer: CheckpointPicture | NoCheckpoint): void;
}

// src/keyboard.d.ts
import type { KeyboardLayoutId } from './swp/control.ts';
/** The setting: detection, translated mode, or a layout the user chose. */
export type LayoutSetting = 'auto' | 'translated' | KeyboardLayoutId;
/** What an `Open` of an rdp target does with the keyboard. */
export interface KeyboardChoice {
    mode: 'physical' | 'translated';
    /** `Open.keyboard`: the layout the host connects with, or `null` for none (US). */
    layout: KeyboardLayoutId | null;
}
/** The keyboard's mode, from the setting and the detected layout. */
export declare function keyboardMode(setting: LayoutSetting, detected: KeyboardLayoutId | null): KeyboardChoice;
/** Whether `value` is a setting's value. */
export declare function isLayoutSetting(value: string): value is LayoutSetting;
/** What a key or pointer event carries that `LockSync` reads. */
export interface ModifierStateLike {
    /** A key event's `code`; a pointer event has none. */
    code?: string;
    /** The event's type: a lock key's `keyup` ends its press. */
    type?: string;
    getModifierState(key: string): boolean;
}
/** The lock states an event reports, as `Sync.locks`: Scroll Lock 1, Num Lock 2, Caps Lock 4. The
 * browser has no Kana lock, so bit 3 is never set. */
export declare function lockStates(e: ModifierStateLike): number;
/** At most one `Sync` per focus, before the first event after it that isn't a lock
 * key's own, and only while `enabled` (a session the page opened and controls). Never while a
 * lock key is down: the `Sync` waits for its release, so it can't land between the press that
 * toggles the server's state and the release. With `changes` (a vnc session's), one more
 * whenever an event after that reports other states than the last sent. */
export declare class LockSync {
    #private;
    constructor(send: (locks: number) => void, enabled: () => boolean, changes?: () => boolean);
    /** The desktop took the keyboard: a `Sync` is due. A lock key held before it isn't known to be
     * held now. */
    focus(): void;
    /** Nothing is due: a new session starts. */
    reset(): void;
    /** A key or pointer event is about to be sent: the lock states go first, if due. */
    before(e: ModifierStateLike): void;
}

// src/player/recording-player.d.ts
import { type DesktopZoom } from '../desktop-session.ts';
import { type ErrorDetail } from '../session.ts';
import type { CheckpointPicture, NoCheckpoint } from './checkpoint.ts';
import type { PlayerSpeed, PlayerState, RecordingKind, TimelineEntry } from './types.ts';
import type { TerminalTheme } from '../terminal-theme.ts';
export type { PlayerSpeed, PlayerState, RecordingKind, TimelineEntry } from './types.ts';
export type { CheckpointPicture, NoCheckpoint, Rgba } from './checkpoint.ts';
/** What a player asks its source for: a terminal's or an agent's cast, a desktop's records from a
 * time (0 at first; a seek's when it asks again), or, with `checkpoints`, a desktop's display
 * checkpoint at a time (Salsa's `recording_checkpoint` with `at_ms`). */
export type RecordingRequest = {
    readonly recording: string;
    readonly format: 'cast';
} | {
    readonly recording: string;
    readonly format: 'records';
    readonly fromMs: number;
} | {
    readonly recording: string;
    readonly format: 'checkpoint';
    readonly atMs: number;
};
/** Answers a recording's bytes: a 2xx `Response` whose body the player reads, or rejects. One that
 * answers a desktop's display checkpoints (`format: 'checkpoint'`) says so with `checkpoints:
 * true`, and a desktop's player then asks it for them; a source made before them answers only
 * casts and records, and is asked for none. */
export type RecordingSource = ((request: RecordingRequest, signal: AbortSignal) => Promise<Response>) & {
    readonly checkpoints?: boolean;
};
export interface PlayerStateDetail {
    readonly state: PlayerState;
    readonly error: ErrorDetail | null;
}
export interface PlayerTimeDetail {
    /** ms */
    readonly position: number;
    /** ms */
    readonly duration: number;
}
export interface PlayerTimelineDetail {
    readonly entries: readonly TimelineEntry[];
    readonly truncated: boolean;
}
export interface PlayerEventMap {
    state: CustomEvent<PlayerStateDetail>;
    time: CustomEvent<PlayerTimeDetail>;
    timeline: CustomEvent<PlayerTimelineDetail>;
}
export interface PlayerOptions {
    readonly recording: string;
    readonly kind: RecordingKind;
    readonly source: RecordingSource;
    /** The client's assets' base URL, as a session's. */
    readonly assets?: string;
    /** A terminal's or an agent's recording's colours, as a terminal session's. */
    readonly theme?: TerminalTheme;
    /** A desktop's recording's zoom: `fit` (the default) or `100%`, as `zoom`. */
    readonly zoom?: DesktopZoom;
}
/** A recording, played in `container`. */
export declare class RecordingPlayer extends EventTarget {
    #private;
    constructor(container: HTMLElement, options: PlayerOptions);
    /** Reads the cast, or the records' summary: `ready` at 0, or `error`. */
    load(): Promise<void>;
    /** Plays from the position. In a user gesture, a desktop's sound starts. */
    play(): void;
    pause(): void;
    /** Shows the recording at `ms`; playing goes on playing from there. */
    seek(ms: number): void;
    get speed(): PlayerSpeed;
    /** 1, 2, 4, 8 or 16; any other is a `RangeError`. A desktop's sound plays up to 8×
     * (`SOUND_SPEED_MAX`), and is silent above. */
    set speed(speed: PlayerSpeed);
    /**
     * A desktop's recording's zoom: `fit` (the default) shows it scaled down to fit the container
     * whole, never scaled up; `100%` one CSS pixel a desktop pixel, scrolling in the container. Live;
     * a terminal's or an agent's recording keeps it and is drawn as it is. Another value is a
     * `RangeError`.
     */
    get zoom(): DesktopZoom;
    set zoom(zoom: DesktopZoom);
    get state(): PlayerState;
    get error(): ErrorDetail | null;
    /** ms */
    get position(): number;
    /** ms */
    get duration(): number;
    get timeline(): readonly TimelineEntry[];
    get truncated(): boolean;
    /** A desktop's frames drawn since `load()`; 0 for a terminal. */
    get presented(): number;
    /** Draws a terminal's or an agent's recording in `theme` from now on, as the option `theme`;
     * a desktop's takes none. */
    setTheme(theme?: TerminalTheme): void;
    /**
     * A desktop's display checkpoint at `ms`, the newest at or before it, for a seek bar's thumbnail:
     * its time (`tMs`, null when there is none yet) and its picture (`image`, RGBA). Answers are kept,
     * so one checkpoint is asked for once. `null` when the source answers none (`checkpoints`), or
     * for a terminal's or an agent's recording; rejects when the source does.
     */
    thumbnail(ms: number, signal?: AbortSignal): Promise<CheckpointPicture | NoCheckpoint | null>;
    /** A terminal's or an agent's visible lines; null for a desktop. */
    screenText(): readonly string[] | null;
    /** Stops, and removes what the player drew. */
    dispose(): void;
    addEventListener<K extends keyof PlayerEventMap>(type: K, listener: (this: RecordingPlayer, ev: PlayerEventMap[K]) => unknown, options?: boolean | AddEventListenerOptions): void;
    addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void;
    removeEventListener<K extends keyof PlayerEventMap>(type: K, listener: (this: RecordingPlayer, ev: PlayerEventMap[K]) => unknown, options?: boolean | EventListenerOptions): void;
    removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void;
}

// src/player/types.d.ts
export type RecordingKind = 'terminal' | 'agent' | 'desktop';
export type PlayerState = 'idle' | 'loading' | 'ready' | 'playing' | 'paused' | 'seeking' | 'ended' | 'error';
export type PlayerSpeed = 1 | 2 | 4 | 8 | 16;
/** A desktop recording's timeline: an agent's call, or one of the recording's marks. */
export interface TimelineEntry {
    readonly tMs: number;
    readonly kind: 'call' | 'mark';
    /** A call's number. */
    readonly call: number | null;
    /** A call's tool. */
    readonly tool: string | null;
    /** A call's reply status; null while it had none. */
    readonly status: number | null;
    /** A mark's words. */
    readonly text: string | null;
}

// src/player/playback-source.d.ts
import type { RecordingSource } from './recording-player.ts';
/** A playback grant, as Salsa's `embed_playback` answers it: what the host's backend hands its
 * page. */
export interface PlaybackGrant {
    /** The grant: a bearer secret for the one recording. Never log it. */
    readonly grant: string;
    /** The recording under Salsa's API, `https://SALSA/api/v1/recordings/ID`: its records are
     * `URL/records`, its asciicast `URL/cast`, a display checkpoint `URL/checkpoint`. */
    readonly url: string;
    /** When the grant stops being accepted (RFC 3339). */
    readonly expires_at: string;
}
/** The host's grant source: asks its backend for a grant for `recording`, which asks Salsa's
 * `embed_playback`. A refusal rejects, best with an error whose `code` is Salsa's. */
export type PlaybackGrantSource = (request: {
    readonly recording: string;
}, signal: AbortSignal) => Promise<PlaybackGrant>;
/**
 * A `RecordingSource` that reads each recording from Salsa with a playback grant from `grants`:
 * `<salsa-player>`'s `source`, or a `RecordingPlayer`'s. It asks for a grant once per recording and
 * keeps it while it lives, and asks again when it is near its end, or when Salsa answers 401 (an
 * expired grant). Salsa's refusal rejects with its `code`.
 */
export declare function playbackSource(grants: PlaybackGrantSource): RecordingSource;

// src/files.d.ts
import type { FilesAccess } from './file-transfers.ts';
/** An upload: `file` to `path` on the target of the terminal session `session`. */
export interface FileUploadRequest {
    readonly session: string;
    /** The path on the target; one that isn't absolute is in the session account's home folder. */
    readonly path: string;
    readonly file: Blob;
    /** Says how much of the file has gone: the source calls it as it sends. */
    readonly progress: (sent: number, total: number) => void;
}
/** A download: `path` on the target of the terminal session `session`. */
export interface FileDownloadRequest {
    readonly session: string;
    readonly path: string;
}
/** Where an uploaded file is: its absolute path on the target, as Salsa answers it. */
export interface FileUploaded {
    readonly path: string;
}
/**
 * The host's file source: moves one file of a terminal session's target. `upload` resolves once
 * the file is in place; `download` to the response whose body is the file, its size as
 * `Content-Length`. A refusal rejects, best with an error whose `code` is Salsa's and whose
 * `detail` (else `message`) says why, in words a person reads. `signal` aborts the transfer: the
 * transfer's `cancel()`.
 */
export interface FileSource {
    upload(request: FileUploadRequest, signal: AbortSignal): Promise<FileUploaded>;
    download(request: FileDownloadRequest, signal: AbortSignal): Promise<Response>;
}
/** A file grant, as Salsa's `embed_files` answers it: what the host's backend hands its page. */
export interface FileGrant {
    /** The grant: a bearer secret for the one session's files. Never log it. */
    readonly grant: string;
    /** The session whose files it moves. */
    readonly session: string;
    /** The session's file under Salsa's API, `https://SALSA/api/v1/live-sessions/ID/file`. */
    readonly url: string;
    /** When the grant stops being accepted (RFC 3339). */
    readonly expires_at: string;
}
/** The host's grant source: asks its backend for a file grant for `session`, which asks Salsa's
 * `embed_files`. A refusal rejects, best with an error whose `code` is Salsa's. */
export type FileGrantSource = (request: {
    readonly session: string;
}, signal: AbortSignal) => Promise<FileGrant>;
/** An embedder's page's access to its sessions' files (`FileMoves`), with a file grant from
 * `grants`, asked for again near its end. */
export declare function fileGrantAccess(grants: FileGrantSource): FilesAccess;
/**
 * A `FileSource` that moves each file with Salsa itself, with a file grant from `grants`:
 * `<salsa-terminal>`'s `files`. It asks for a grant once per session and keeps it while it lives,
 * and asks again when it is near its end, or when Salsa answers 401 (an expired grant). An
 * upload's progress is what has gone; Salsa's refusal rejects with its `code` and its `detail` as
 * the message.
 */
export declare function fileGrantSource(grants: FileGrantSource): FileSource;

// src/shown.d.ts
/** `text` with what a screen draws as nothing written out: for whoever shows a held act to the
 * person who decides on it. */
export declare const shown: (text: string) => string;
