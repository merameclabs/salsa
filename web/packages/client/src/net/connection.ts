// The client's SWP connection: the ticketed handshake, the heartbeat, and its session on the
// terminal channel, or a desktop's input, cursor and display channels (crates/salsa-proto/README.md
// §6b, §7, §7a). The net worker owns it.
//
// A desktop session's main channel is 16: from its `Opened`, `Joined` or `Resumed`, the
// client takes channels 1 (notices), 4 (the cursor), 16 (the display) and 17 (the gateway's video),
// each reassembled up to its limit, and sends the controller's `Pointer` and `KeySym` on
// 1. Channel 6 is the desktop's clipboard: the controller's `Text` at a paste, and the
// text copied on the target, which only the controller is sent. Its text is never logged. Display and video payloads go to the display worker untouched, between a `begin` at each
// attachment and an `end` when it ends; this worker decodes no pixels. The page's egress
// goes with a desktop's `Open`, and with every `Join` and `Resume`.
//
// It connects nowhere until it launches. Each attachment, an `Open`, a
// `Join` or a resume, gets a ticket of its own from the host's `TicketSource`,
// which the net worker asks through the page's thread with the session's public key: Salsa's
// app's source calls `launch_create` and `ticket_redeem` (web/app/src/tickets.ts), an embedder's
// asks its backend. This module calls no HTTP API. A new transport to the ticket's URL carries the
// ticket in `Hello` and signs the edge's `Challenge` (pop.ts), and the attachment follows its
// `Proof` at once, before `Welcome`. The previous one, if any, is closed then. After a session
// ends, its transport stays open until the next launch. A host that knows where its tickets go
// has the connection made while the ticket is asked (`dialAhead`): WSS alone, or the race with
// WebTransport, as the ticket's own connection would be. An edge that sends its `Challenge` ahead
// of `Hello` (transport.ts) has its `Proof`, and the attachment, right behind `Hello`.
//
// A session outlives its WebSocket: after a drop the client launches a resume with backoff (100,
// 200, 400 and 800 ms, then every 2 s) and sends `Resume` from the last diff it handed to the
// emulator. The emulator applies diffs in the order they were posted, so a diff from that
// point always lands on the screen it was computed against.
//
// A target may ask keyboard-interactive questions while the session opens, or while
// a join opens a tty job's watch session that logs in as the person: each `AuthPrompt` goes to
// the page, whose answers go back as one `AuthAnswer`. Neither is logged.
//
// For typeahead the client also times its own `Ping`s, at `Welcome` and every second, and
// smooths the round trips as RFC 6298 does (the first sample, then α = 1/8).

import type { ClipboardFormats } from '../clipboard.ts';
import {
  Channel,
  MAX_AUDIO_MESSAGE,
  type AudioCodec,
  type AudioMessage,
  decodeAudio,
  DISPLAY_CHANNEL,
  VIDEO_CHANNEL,
  type Closed,
  type Egress,
  type ControlMessage,
  DecodeError,
  type Diff,
  MAX_USER_AGENT,
  MAX_FRAME_PAYLOAD,
  Reassembler,
  type Role,
  SUPPORTED_VERSIONS,
  type Frame,
  type TerminalMessage,
  ByteWriter,
  decodeClipboard,
  decodeControl,
  decodeCursor,
  decodeInput,
  encodeClipboard,
  encodeFeedback,
  MAX_RECEIVED_HELD_MS,
  decodeDisplay,
  decodeVarint,
  readMessage,
  uint,
  DisplayMsgType,
  VideoMsgType,
  type VisibilityState,
  type FilesMessage,
  type VideoCodec,
  type KeyboardLayoutId,
  type Act,
  encodeInput,
  leaseRequest,
  MAX_CLIPBOARD_RICH,
  decodeTerminal,
  encodeControl,
  encodeDatagram,
  encodeFrame,
  encodeMessageFrames,
  encodedMessageLength,
  encodeTerminal,
  FLAG_MORE,
  MAX_PASTE,
} from '../swp/index.ts';
import type {
  AppearanceState,
  CursorState,
  KeyInput,
  ModesState,
  MouseInput,
  NetState,
  NoticeState,
  PointerInput,
  PointerSent,
  PromptState,
  Proxmox,
  Redirect,
  SessionState,
} from './protocol.ts';
import { Liveness, livenessLookMs } from './liveness.ts';
import { type HeldAck, StillAcks } from './still-ack.ts';
import { sessionBusy } from './protocol.ts';
import { type PopJwk, popInput, publicJwk, signPop } from './pop.ts';
import { LAUNCH_AHEAD_MS, type CheckedTicket, type DialAhead, TicketError, type TicketRequest, type TicketSource, checkDialAhead, checkTicket } from './tickets.ts';
import {
  CLOSE_LOST,
  type Closing,
  type Dialers,
  type Race,
  type Transport,
  type TransportMode,
  alone,
  connect,
  pageDialers,
  withFallback,
  wssAlone,
} from './transport.ts';

/** Control messages are small; the 16 MiB protocol limit is for bulk channels. */
const CONTROL_MESSAGE_LIMIT = 64 * 1024;
/** A desktop's input channel carries small notices. */
const INPUT_MESSAGE_LIMIT = 64 * 1024;
/** A desktop's cursor and display messages: a tile's worst case is about 262 KiB. */
const DESKTOP_MESSAGE_LIMIT = 1024 * 1024;
/** The longest a `Received` waits for its frame's `Presented`, to go with it in one message:
 * a frame's two feedback messages were two WebSocket
 * messages, about 80 bytes each on the wire, most of what the browser sent while a desktop
 * drew. The page presents within a few ms of the `FrameEnd`; a frame that takes longer sends its
 * `Received` alone at this, and the server takes `held_ms` off when it came. */
export const RECEIVED_HOLD_MS = 25;
/** A desktop's clipboard channel: a `Text` of 1 MiB, plus its header; since
 * the rich clipboard, a `Rich` at its largest. */
const CLIPBOARD_MESSAGE_LIMIT = MAX_CLIPBOARD_RICH;
/** A desktop's video messages: an access unit of up to 3 MiB. */
const VIDEO_MESSAGE_LIMIT = 4 * 1024 * 1024;
/** Reconnect delays after a drop, then the last one forever. */
const RECONNECT_DELAYS_MS = [100, 200, 400, 800, 2000] as const;
/** Messages larger than this go out one frame per WebSocket message (the server takes ≤ 1 MiB). */
const SPLIT_ABOVE = 256 * 1024;
/** How often the client times a round trip. */
const RTT_PROBE_MS = 1000;
/** RFC 6298's α. */
const SRTT_GAIN = 1 / 8;

/** The most bulk-stream bytes kept for an attachment that hasn't been answered yet: a video
 * message, and room beside it. */
const HELD_BULK_LIMIT = 8 * 1024 * 1024;
/** The longest a connection dialed ahead of its ticket (`dialAhead`) waits for it, from its dial:
 * the edge closes a connection that hasn't shaken hands 5 s after its upgrade (SWP §7, the
 * first-frame deadline), so one that waited longer is closed unused, and its ticket dials anew.
 * A launch and its redeem take about two round trips. */
export const DIAL_AHEAD_MS = 2000;
export { LAUNCH_AHEAD_MS };
const CLOSE_PROTOCOL_ERROR = 4000;
const CLOSE_HEARTBEAT_TIMEOUT = 4002;
const CLOSE_TICKET_REFUSED = 4003;
/** Planned maintenance: the session moved to another edge of the server, which resumes it now. */
const CLOSE_MOVED = 4005;

/** Errors that a session shrugs off: a viewer's dropped input, retired messages, an answer that
 * answers no outstanding prompt. */
const BENIGN_ERRORS = new Set(['not_controller', 'unsupported', 'no_prompt']);

/** The certificate a refused `Open`'s target presented: a `certificate_mismatch`'s message
 * `presented SHA256HEX` (SWP §7a), its 64 lowercase hex digits; null for any other. */
export function presentedIn(code: string, message: string | undefined): string | null {
  if (code !== 'certificate_mismatch' || message === undefined) return null;
  return /^presented ([0-9a-f]{64})$/.exec(message)?.[1] ?? null;
}

/** Why a refused `Open`'s target is unsupported: a `target_unsupported`'s message (SWP §7a),
 * `legacy` (a lean session's RDP host draws without the graphics pipeline) or `drawing` (the host
 * draws with something Salsa doesn't relay yet); null for any other. */
export function unsupportedIn(code: string, message: string | undefined): 'legacy' | 'drawing' | null {
  if (code !== 'target_unsupported') return null;
  return message === 'legacy' || message === 'drawing' ? message : null;
}

/** Why a refused `Open`'s target can't be reached: a `target_unreachable`'s message (SWP §7a),
 * `waiting` (a computer an enrolment key enrolled waits for an admin to admit it) or `offline` (a
 * computer's Salsa client isn't connected); null for any other. */
export function unreachableIn(code: string, message: string | undefined): 'waiting' | 'offline' | null {
  return code === 'target_unreachable' && (message === 'waiting' || message === 'offline') ? message : null;
}

/** Each word for why an RDS broker's redirect wasn't followed, with the one code it is said with. */
const REDIRECTS: Readonly<Record<Redirect, string>> = {
  no_session_hosts: 'target_unsupported',
  unnamed_session_host: 'target_unsupported',
  unlisted_session_host: 'target_denied',
  session_host_pin: 'certificate_mismatch',
  redirected_again: 'target_protocol',
};

/** Each word for why a Proxmox console didn't open, with the one code it is said with. */
const PROXMOX: Readonly<Record<Proxmox, string>> = {
  proxmox_not_running: 'target_unreachable',
  proxmox_refused: 'target_unreachable',
  proxmox_token: 'auth_failed',
};

/** `message` when it is one of `words`, said with its own code; null for any other. */
function wordIn<W extends string>(words: Readonly<Record<W, string>>, code: string, message: string | undefined): W | null {
  if (message === undefined || !Object.hasOwn(words, message)) return null;
  const word = message as W;
  return words[word] === code ? word : null;
}

/** Why a refused `Open`'s RDS broker redirect wasn't followed: its message (SWP §7a) when it is one
 * of [`Redirect`]'s words, said with its own code; null for any other. */
export function redirectIn(code: string, message: string | undefined): Redirect | null {
  return wordIn(REDIRECTS, code, message);
}

/** Why a refused `Open`'s Proxmox console didn't open: its message (SWP §7a) when it is one of
 * [`Proxmox`]'s words, said with its own code; null for any other. */
export function proxmoxIn(code: string, message: string | undefined): Proxmox | null {
  return wordIn(PROXMOX, code, message);
}

/** Cuts `s` to at most `max` UTF-8 bytes, on a character boundary. */
export function truncateUtf8(s: string, max: number): string {
  // `encodeInto` stops before a character that doesn't fit.
  const { read } = new TextEncoder().encodeInto(s, new Uint8Array(max));
  return s.slice(0, read);
}

/** `payload` in a buffer of its own, so it can be transferred. */
function ownBuffer(payload: Uint8Array): Uint8Array {
  return payload.byteOffset === 0 && payload.byteLength === payload.buffer.byteLength ? payload : payload.slice();
}

/** The delay before reconnect attempt `n` (0-based). */
function reconnectDelay(n: number): number {
  return RECONNECT_DELAYS_MS[Math.min(n, RECONNECT_DELAYS_MS.length - 1)]!;
}

/** What a connection reports to its owner. */
export interface ConnectionEvents {
  state(state: NetState): void;
  session(state: SessionState): void;
  /** A diff for the page, after the acks that were held for it (often none). */
  diff(diff: Diff, held: HeldAck[]): void;
  modes(modes: ModesState): void;
  notice(notice: NoticeState): void;
  /** What the session's files have to say, to the person in control. */
  files(message: FilesMessage): void;
  /** Text the remote program copied: only the controller gets it. */
  clipboard(text: string): void;
  /** What was copied on a desktop's target (channel 6): only the controller gets it. */
  desktopClipboard(clip: ClipboardFormats): void;
  /** A round of the target's keyboard-interactive prompts, while the session opens. */
  prompt(prompt: PromptState): void;
  /** A new smoothed round trip, in milliseconds. */
  rtt(srttMs: number): void;
  /** `echo_ack`s that were held (still-ack.ts) and are the page's now, with no diff. */
  echoAcks?(acks: HeldAck[]): void;
  /** A desktop attachment begins or ends: the display worker starts again at an `Epoch`, or,
   * for a resume that `continues` the display stream, keeps its state. */
  displayEdge(edge: 'begin' | 'end', continues?: boolean, stills?: boolean, passthrough?: boolean): void;
  /** A display-channel message's payload, in a buffer of its own, for the display worker. */
  display(payload: Uint8Array): void;
  /** A video-channel message's payload, in a buffer of its own, for the display worker. */
  video(payload: Uint8Array): void;
  /** A desktop's cursor shape. */
  cursor(cursor: CursorState): void;
  /** Where a desktop's pointer is, in desktop pixels. */
  cursorPosition(x: number, y: number): void;
  /** What a watched agent just did. */
  act(act: Act): void;
  /** A `Pointer` went out: its number and path, for the test hook. */
  pointerSent(sent: PointerSent): void;
  /** A desktop's sound (channel 7): one frame, as a datagram or on the stream, and its
   * bytes (the datagram's, or the stream frame's, header included). */
  audio(frame: AudioMessage, datagram: boolean, bytes: number): void;
}

/** A session's state when a `Closed` arrives: an exit or the client's `Close` is a normal end. */
export function closedState(session: SessionState, m: Closed): SessionState {
  const state: SessionState = { ...session, status: 'closed' };
  delete state.error;
  if (m.reason !== 'exit' && m.reason !== 'client_closed') {
    state.status = 'error';
    state.error = m.reason;
  }
  if (m.exit_status !== undefined) state.exitStatus = m.exit_status;
  if (m.exit_signal !== undefined) state.exitSignal = m.exit_signal;
  return state;
}

/** How the session is being attached on the current WebSocket. */
type Pending =
  | {
      type: 'open';
      target: string;
      cols: number;
      rows: number;
      desktop?: boolean;
      size?: [number, number];
      keyboard?: KeyboardLayoutId;
      /** An rdp target: `Open` asks for its sound, when the page can play it. */
      audio?: boolean;
      /** An rdp target: `Open.scale`. */
      scale?: number;
    }
  | { type: 'join'; sessionId: string }
  | { type: 'resume' };

/** A ticket asked ahead of its `Open` (`launchAhead`): the target, the source's answer, how the
 * request is given up, and the timer that gives it up. */
interface Early {
  target: string;
  issued: Promise<unknown>;
  abort: AbortController;
  timer: ReturnType<typeof setTimeout>;
}

/** The session error for a ticket source's failure: a `TicketError`'s code, or `ticket_source`.
 * The worker rebuilds a page source's `TicketError` (worker.ts). */
function ticketFailure(e: unknown): string {
  return e instanceof TicketError ? e.code : 'ticket_source';
}

/** The status while `pending` connects. */
function connectingStatus(pending: Pending): 'connecting' | 'reconnecting' {
  return pending.type === 'resume' ? 'reconnecting' : 'connecting';
}

/** Failures a resume shrugs off: it asks for a ticket again with the backoff. `ticket_source` is
 * a source that failed without naming a refusal; `store_away`, a server
 * whose store is away for now, while the session goes on there. */
const RETRIED = new Set(['busy', 'store_away', 'launch_failed', 'ticket_refused', 'ticket_source']);

/** A connection made ahead of its ticket (`dialAhead`): where, pinned to what, the attempt, and
 * its transport once one is ready. */
interface Ahead {
  url: string;
  hashes: string[];
  race: Race;
  link: Transport | null;
  timer: ReturnType<typeof setTimeout>;
}

/** Where the connection gets its tickets, and how it reaches the edge: `?transport=`'s mode, and
 * the dialers (the page's own, at each ticket's URL, unless a test brings its own: the same at
 * every URL, or each URL's). */
export interface ConnectionOptions {
  tickets: TicketSource;
  mode?: TransportMode;
  dialers?: Dialers | ((url: string) => Dialers);
  /** Where the host expects the tickets to go, connected to at each launch (`dialAhead`). */
  dialAhead?: string | DialAhead | null;
}

export class SwpConnection {
  readonly #userAgent: string;
  readonly #keys: CryptoKeyPair;
  readonly #jwk: Promise<PopJwk>;
  readonly #events: ConnectionEvents;
  readonly #mode: TransportMode;
  readonly #tickets: TicketSource;
  readonly #dialers: Dialers | ((url: string) => Dialers) | null;
  readonly #dialAhead: string | DialAhead | null;
  /** Aborts the ticket request in flight, when a newer one replaces it or the connection goes. */
  #ticketAbort: AbortController | null = null;
  /** The connection made while the current launch's ticket is asked (`dialAhead`), to `url` with
   * the certificate `hashes`, and its transport once one is ready, until its ticket takes it or it
   * is closed: each launch, and `close()`, closes the one before. */
  #ahead: Ahead | null = null;
  /** The transport that carries the connection, once the race is decided. */
  #link: Transport | null = null;
  /** The transports being tried, until one is ready. */
  #race: Race | null = null;
  /** Frames from bulk streams that came before the attachment's `Opened`, `Joined` or `Resumed`
   * (README §3a: order doesn't hold between streams), and their size. */
  #held: Frame[] = [];
  #heldBytes = 0;
  #control = new Reassembler(CONTROL_MESSAGE_LIMIT);
  #terminal = new Reassembler();
  #input = new Reassembler(INPUT_MESSAGE_LIMIT);
  #cursor = new Reassembler(DESKTOP_MESSAGE_LIMIT);
  #clipboard = new Reassembler(CLIPBOARD_MESSAGE_LIMIT);
  /** A desktop's sound (channel 7). */
  #audio = new Reassembler(MAX_AUDIO_MESSAGE);
  #display = new Reassembler(DESKTOP_MESSAGE_LIMIT);
  #video = new Reassembler(VIDEO_MESSAGE_LIMIT);
  /** Nothing but control messages (and a terminal's `Modes`) since the attachment's
   * `Opened`, `Joined` or `Resumed`; a `Watchers` now came with it. */
  #quiet = false;
  /** The egress this page asks for: sent with a desktop's `Open`, and every `Join` and
   * `Resume`. */
  #egress: Egress = 'v';
  #state: NetState = { status: 'idle', version: null, transport: null, path: null };
  /** The transport whose `Challenge` is being signed, until its `Proof` goes (`#prove`). */
  #proving: Transport | null = null;
  /** The `Hello` that waits for that `Proof`, when the `Challenge` came ahead of it. */
  #hello: ControlMessage | null = null;
  /** The handshake's flight, while it is gathered into one write (`#prove`). */
  #flight: Uint8Array<ArrayBuffer>[] | null = null;
  /** The current WebSocket's ticket, until `Welcome`. */
  #issued: CheckedTicket | null = null;
  /** The `Error` code the server refused the current WebSocket's handshake with. */
  #refusal: string | null = null;
  /** Counts launches, so that a stale one's answer is ignored. */
  #launches = 0;
  #heartbeatMs = 0;
  /** Whether the server is still there (`liveness.ts`), from its `Welcome` on. */
  #liveness: Liveness | null = null;
  #livenessTimer: ReturnType<typeof setInterval> | undefined;
  /** The current or last session, if any. */
  #session: SessionState | null = null;
  /** The slot to resume after a drop. */
  #viewerId: string | null = null;
  /** The last diff handed to the emulator. */
  #lastSeq = 0;
  /** Which diffs carry an ack alone and needn't go to the page. */
  readonly #stillAcks = new StillAcks(
    (acks) => this.#events.echoAcks?.(acks),
    () => performance.timeOrigin + performance.now(),
  );
  /** The emulator was replaced: the next `Resume` asks for everything (`last_seq` 0). */
  #resync = false;
  /** The display stream's messages since its `Epoch` that the page holds (0: none, or
   * none it can continue from), and whether the epoch is a layout epoch (passthrough). */
  #displaySeq = 0;
  #layout = false;
  /** The page lost its picture since the last `Epoch`: the stream starts again at the next one,
   * which is its message 1 (a `lean` primary's), whatever came
   * between that the server sent before it heard `Lost`. */
  #restarts = false;
  /** The `display_seq` the last `Resume` carried. */
  #resumedFrom: number | undefined;
  /** The newest frame `Presented` reported for the display stream. */
  #presentedSent = 0;
  /** A `Received` waiting for its frame's `Presented` (`RECEIVED_HOLD_MS`): its frame, and when
   * its `FrameEnd` came. */
  #heldReceived: { frame: number; at: number } | null = null;
  #heldTimer: ReturnType<typeof setTimeout> | undefined;
  /** The page's visibility: sent while a session's channels are open, and right after
   * they open when it isn't `visible`. A terminal's says only whether a person watches it
   * (require_observer). */
  #visibility: VisibilityState = 'visible';
  /** Follow along: sent at each change while a desktop is attached, and
   * after each attachment while on. */
  #follow = false;
  /** What to send once the handshake finishes. */
  #pending: Pending | null = null;
  /** The ticket asked ahead of an open (`launchAhead`), until that open takes it. */
  #early: Early | null = null;
  /** The `Pending` whose `Open`, `Join` or `Resume` went on the current transport. */
  #sent: Pending | null = null;
  /** `close()` sent `Close`: a drop now ends the session instead of resuming it. */
  #closing = false;
  /** The attached session's main channel, while its channels are open on this WebSocket: 3 for a
   * terminal, 16 for a desktop. */
  #main: number | null = null;
  #attempt = 0;
  #reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  /** The browser's look, for `Open` and the controller's `Appearance`. */
  #appearance: AppearanceState | null = null;
  #rttTimer: ReturnType<typeof setInterval> | undefined;
  /** The client's own pings in flight: nonce → when sent. */
  #pings = new Map<number, number>();
  #pingNonce = 0;
  #srtt: number | null = null;
  /** When the last round-trip probe went, and how one is sent while probes run. */
  #probedAt = 0;
  #probe: (() => void) | null = null;
  /** The last `Pointer`'s number in this attachment (0 before one), and its
   * buttons, which make the next one with no wheel motion. */
  #pointerSeq = 0;
  #pointerButtons = 0;
  /** The page can play Opus, so its attachments ask for sound. */
  #audioAsked = false;
  #audioAac = false;
  /** The codecs of the gateway's video the page decodes, once it said (`askVideo`). */
  #videoCodecs: VideoCodec[] | null = null;
  /** The test hook's lossy link: every this many channel-7 datagrams, one is discarded first. */
  #dropAudioEvery = 0;
  #audioDatagrams = 0;

  /** `keys` is the session's proof-of-possession key pair; nothing connects until a launch, which
   * asks `options.tickets` for a ticket. Each ticket names the WSS endpoint it connects to;
   * WebTransport is at the same host, port, path and query. */
  constructor(userAgent: string, keys: CryptoKeyPair, events: ConnectionEvents, options: ConnectionOptions) {
    this.#mode = options.mode ?? 'auto';
    this.#tickets = options.tickets;
    this.#dialers = options.dialers ?? null;
    this.#dialAhead = options.dialAhead ?? null;
    this.#userAgent = userAgent;
    this.#keys = keys;
    this.#jwk = publicJwk(keys.publicKey);
    this.#events = events;
    this.#emit();
  }

  get state(): NetState {
    return this.#state;
  }

  /**
   * An open of `target` is coming, once the page knows what its `Open` asks for (a desktop's
   * egress waits for what the browser draws and decodes; a terminal's size for its font): its
   * ticket is asked now, and the connection dialed ahead of it (`dialAhead`), so that neither
   * waits for that. The `open` or `openDesktop` of the same target that follows takes the ticket,
   * or its failure; any other attachment, a `close()`, or `LAUNCH_AHEAD_MS` gives it up. One at a
   * time, and only while nothing else is launched.
   */
  launchAhead(target: string): void {
    if (this.#busy() || this.#early !== null || this.#ticketAbort !== null) return;
    const abort = new AbortController();
    this.#ticketAbort = abort;
    if (this.#dialAhead !== null) this.dialAhead(this.#dialAhead);
    const issued = this.#jwk.then((jwk) => {
      abort.signal.throwIfAborted();
      return this.#tickets({ kind: 'open', target, jwk }, abort.signal);
    });
    // Its failure is the open's to hear (`#launch`).
    issued.catch(() => {});
    const early: Early = { target, issued, abort, timer: setTimeout(() => this.#dropEarly(early), LAUNCH_AHEAD_MS) };
    this.#early = early;
  }

  /** Gives up the ticket asked ahead (`early`, or whichever there is), and its connection. */
  #dropEarly(early: Early | null = this.#early): void {
    if (early === null || this.#early !== early) return;
    this.#early = null;
    clearTimeout(early.timer);
    early.abort.abort();
    if (this.#ticketAbort === early.abort) this.#ticketAbort = null;
    this.#dropAhead();
  }

  /** The ticket asked ahead for `pending`, if it is the open that was coming; any other is
   * given up. */
  #takeEarly(pending: Pending): Early | null {
    const early = this.#early;
    if (early === null) return null;
    if (pending.type !== 'open' || pending.target !== early.target || this.#ticketAbort !== early.abort) {
      this.#dropEarly();
      return null;
    }
    this.#early = null;
    clearTimeout(early.timer);
    return early;
  }

  /** Launches `pending` and connects with its ticket. A newer launch makes this one stale. */
  async #launch(pending: Pending): Promise<void> {
    const launch = ++this.#launches;
    const early = this.#takeEarly(pending);
    // A ticket asked ahead keeps the connection dialed with it.
    if (early === null) this.#dropAhead();
    if (!this.#connected()) this.#update({ status: connectingStatus(pending), version: null });
    let abort: AbortController;
    if (early === null) {
      this.#ticketAbort?.abort();
      abort = new AbortController();
      this.#ticketAbort = abort;
      if (this.#dialAhead !== null) this.dialAhead(this.#dialAhead);
    } else {
      abort = early.abort;
    }
    let issued: CheckedTicket | null;
    try {
      if (early === null) {
        const request = await this.#request(pending);
        // Given up (`close()`) while the key was read: the source isn't asked.
        if (abort.signal.aborted) return;
        issued = checkTicket(await this.#tickets(request, abort.signal));
      } else {
        issued = checkTicket(await early.issued);
      }
    } catch (e) {
      if (launch === this.#launches) {
        // The request is over: the next `launchAhead` isn't held back by it.
        this.#ticketAbort = null;
        this.#launchFailed(pending, ticketFailure(e));
      }
      return;
    }
    if (launch !== this.#launches) return;
    this.#ticketAbort = null;
    if (issued === null) {
      this.#launchFailed(pending, 'ticket_invalid');
      return;
    }
    if (this.#pending === pending) this.#connect(issued, pending);
  }

  /**
   * The host expects the ticket being asked to name this URL (`wss://AUTHORITY/swp`) and, with
   * `webtransport`, to offer these certificate hashes: the connection is made now, as that
   * ticket's would be (`connect`: WSS alone, or the race with WebTransport), so that its
   * handshakes overlap the launch and the redeem rather than follow them. The ticket goes on it
   * when it names that URL and would connect the same way (`#plan`); otherwise, or after
   * `DIAL_AHEAD_MS`, it is closed unused, having sent nothing. With no launch in flight, under
   * `?transport=webtransport` with no hash to pin, or a URL the connection may not dial, it does
   * nothing.
   */
  dialAhead(where: string | DialAhead): void {
    if (this.#ticketAbort === null || this.#ahead !== null) return;
    const checked = checkDialAhead(where);
    if (checked === null) return;
    const dialers = this.#dialersAt(checked.url);
    if (this.#mode === 'webtransport' && (checked.hashes.length === 0 || dialers.webtransport === null)) return;
    const race = connect(this.#mode, checked.hashes, dialers);
    // Waited too long, or lost while it waits (the network, the edge's deadline): closed and
    // forgotten, so its ticket dials anew.
    const drop = () => {
      if (this.#ahead === ahead) this.#dropAhead();
    };
    const ahead: Ahead = { ...checked, race, link: null, timer: setTimeout(drop, DIAL_AHEAD_MS) };
    this.#ahead = ahead;
    race.ready.then((link) => {
      if (this.#ahead !== ahead) return;
      ahead.link = link;
      link.onclose = drop;
    }, drop);
  }

  /** Closes the connection made ahead, if any: what still dials, and the transport that is ready. */
  #dropAhead(): void {
    const ahead = this.#ahead;
    if (ahead === null) return;
    this.#ahead = null;
    clearTimeout(ahead.timer);
    ahead.race.cancel();
    if (ahead.link !== null) {
      ahead.link.onclose = null;
      ahead.link.close(1000);
    }
  }

  /** How a ticket with these certificate `hashes` connects at `dialers`: `wss` alone, or
   * WebTransport pinned to them (raced, or alone under `?transport=webtransport`). Two tickets
   * with the same plan to the same URL make the same connection. */
  #plan(hashes: string[], dialers: Dialers): string {
    return wssAlone(this.#mode, hashes, dialers) ? 'wss' : [...hashes].sort().join(',');
  }

  /** What the host is asked for: the attachment, and the session's public key. */
  async #request(pending: Pending): Promise<TicketRequest> {
    const jwk = await this.#jwk;
    switch (pending.type) {
      case 'open':
        return { kind: 'open', target: pending.target, jwk };
      case 'join':
        return { kind: 'join', session: pending.sessionId, jwk };
      case 'resume':
        return { kind: 'resume', session: this.#session?.sessionId ?? '', viewer: this.#viewerId ?? '', jwk };
    }
  }

  /** A launch that got no ticket: a resume retries unless its session is gone; an open or a
   * join fails. */
  #launchFailed(pending: Pending, code: string): void {
    this.#dropAhead();
    if (pending.type === 'resume' && RETRIED.has(code)) {
      this.#retry();
      return;
    }
    this.#pending = null;
    if (pending.type === 'resume') this.#viewerId = null;
    this.#updateSession({ status: 'error', error: code });
    if (!this.#connected()) this.#update({ status: pending.type === 'resume' ? 'closed' : 'idle', detail: code });
  }

  /** Launches the resume again, after the backoff, or after `delay`. */
  #retry(delay?: number): void {
    this.#pending = { type: 'resume' };
    delay ??= reconnectDelay(this.#attempt++);
    this.#update({ status: 'reconnecting', version: null, detail: `retrying in ${delay} ms` });
    const pending = this.#pending;
    this.#reconnectTimer = setTimeout(() => void this.#launch(pending), delay);
  }

  /** Whether a transport carries the connection, or is being tried. */
  #connected(): boolean {
    return this.#link !== null || this.#race !== null;
  }

  /** Connects with a ticket that is already redeemed: on the connection made ahead for it, when
   * it fits (`dialAhead`); otherwise the transports race (or the page's `?transport=` picks one),
   * and `Hello` goes on the winner alone. The loser never sent a frame, so the single-use ticket is
   * spent once. */
  #connect(issued: CheckedTicket, pending: Pending): void {
    // The previous connection ends now; its close is no longer this connection's concern.
    const previous = this.#link;
    this.#dropSocket();
    previous?.close(1000);
    this.#issued = issued;
    this.#refusal = null;
    this.#sent = null;
    this.#proving = null;
    this.#hello = null;
    this.#control = new Reassembler(CONTROL_MESSAGE_LIMIT);
    this.#resetChannels();
    const dialers = this.#dialersAt(issued.url);
    const ahead = this.#ahead;
    let race: Race;
    if (ahead !== null && ahead.url === issued.url && this.#plan(ahead.hashes, dialers) === this.#plan(issued.hashes, dialers)) {
      this.#ahead = null;
      clearTimeout(ahead.timer);
      race = ahead.race;
    } else {
      this.#dropAhead();
      race = connect(this.#mode, issued.hashes, dialers);
    }
    // A ticket to the session's node's own URL, and the instance's beside it,
    // which `?transport=webtransport` never falls back to.
    const fallback = issued.fallback;
    if (fallback !== null && this.#mode !== 'webtransport') {
      race = withFallback(race, () => alone(this.#dialersAt(fallback).wss()), dialers);
    }
    this.#race = race;
    this.#update({ status: connectingStatus(pending), version: null });
    race.ready.then(
      (link) => {
        if (race !== this.#race) {
          link.close(1000);
          return;
        }
        this.#race = null;
        this.#link = link;
        link.onframes = (frames, bulk) => {
          if (link === this.#link) this.#receive(frames, bulk);
        };
        link.onfault = (detail) => {
          if (link === this.#link) this.#fail(CLOSE_PROTOCOL_ERROR, detail);
        };
        link.ondatagram = (frame) => {
          if (link === this.#link) this.#datagram(frame);
        };
        link.onerror = () => {
          if (link === this.#link && this.#state.status !== 'reconnecting') {
            this.#update({ status: 'error', detail: 'connection error' });
          }
        };
        link.onclose = (closing) => {
          if (link === this.#link) this.#closed(closing);
        };
        this.#update({ transport: link.name, path: fallback === null ? null : race.fellBack ? 'fallback' : 'direct' });
        const hello: ControlMessage = {
          type: 'Hello',
          versions: [...SUPPORTED_VERSIONS],
          client_mode: 'desktop',
          user_agent: truncateUtf8(this.#userAgent, MAX_USER_AGENT),
          ticket: issued.ticket,
          // Each VideoFrame's VideoReceived (#videoReceived): the server may wait for them.
          video_received: true,
          // The display worker draws `VideoFrame.coded` and `Exact` (display/worker.ts), a
          // zstd frame's too.
          exact: true,
          // And a `Screen`, a desktop's first picture as it is.
          screen: true,
          exact_zstd: true,
          // And unpacks a `Packed` of many messages (display/unpack.ts).
          packed_many: true,
        };
        // The edge's `Challenge` came ahead (the transport kept it, and handed it over as the
        // handlers were set): `Hello` waits the moment its `Proof` takes to sign, and goes with it.
        if (this.#proving === link) this.#hello = hello;
        else this.#send(hello);
      },
      () => {
        // Nothing connected: as a WebSocket that can't connect.
        if (race !== this.#race) return;
        if (this.#state.status !== 'reconnecting') this.#update({ status: 'error', detail: 'connection error' });
        this.#closed({ code: CLOSE_LOST, reason: '' });
      },
    );
  }

  /** The dialers at `url`: a test's, or the page's own. */
  #dialersAt(url: string): Dialers {
    const dialers = this.#dialers;
    if (typeof dialers === 'function') return dialers(url);
    return dialers ?? pageDialers(url);
  }

  /** Forgets the current transport, or the ones being tried, and everything kept per connection. */
  #dropSocket(): void {
    clearInterval(this.#livenessTimer);
    this.#liveness = null;
    clearInterval(this.#rttTimer);
    this.#pings.clear();
    const race = this.#race;
    this.#race = null;
    race?.cancel();
    this.#link = null;
    this.#detach();
  }

  /** The session's channels close: a desktop's display ends until the next attachment, and what
   * the bulk streams brought for this one is dropped. */
  #detach(): void {
    // A held Received belongs to this attachment, as one lost in flight would.
    this.#heldReceived = null;
    clearTimeout(this.#heldTimer);
    if (this.#main === DISPLAY_CHANNEL) this.#events.displayEdge('end');
    this.#main = null;
    this.#held = [];
    this.#heldBytes = 0;
  }

  #resetChannels(): void {
    this.#terminal = new Reassembler();
    this.#input = new Reassembler(INPUT_MESSAGE_LIMIT);
    this.#cursor = new Reassembler(DESKTOP_MESSAGE_LIMIT);
    this.#clipboard = new Reassembler(CLIPBOARD_MESSAGE_LIMIT);
    this.#audio = new Reassembler(MAX_AUDIO_MESSAGE);
    this.#display = new Reassembler(DESKTOP_MESSAGE_LIMIT);
    this.#video = new Reassembler(VIDEO_MESSAGE_LIMIT);
  }

  #closed(e: Closing): void {
    this.#dropSocket();
    const handshaking = this.#issued !== null;
    this.#issued = null;
    const refused = this.#refusal ?? (e.code === CLOSE_TICKET_REFUSED ? 'ticket_refused' : null);
    const pending = this.#pending;
    if (handshaking && pending !== null && pending.type !== 'resume') {
      // The edge refused the ticket, or the connection failed before Welcome.
      this.#pending = null;
      this.#updateSession({ status: 'error', error: refused ?? 'connection_lost' });
      this.#update({ status: 'error', closeCode: e.code, detail: e.reason || `closed with code ${e.code}` });
      return;
    }
    const live = this.#busy();
    if (live && this.#closing) {
      // `Close` was sent: the session ends with this connection.
      this.#pending = null;
      this.#viewerId = null;
      this.#closeHere();
    } else if (live && this.#viewerId !== null && (handshaking || e.code !== CLOSE_PROTOCOL_ERROR)) {
      // The session is still there: launch a resume, after the backoff; one that moved to another
      // edge (planned maintenance) at once, the backoff untouched.
      this.#state = { ...this.#state, closeCode: e.code };
      this.#retry(e.code === CLOSE_MOVED ? 0 : undefined);
      return;
    } else if (live) {
      this.#updateSession({ status: 'error', error: 'connection_lost' });
    }
    const normal = e.code === 1000 || e.code === 1001;
    this.#update({
      status: this.#state.status === 'error' || !normal ? 'error' : 'closed',
      closeCode: e.code,
      detail: e.reason || this.#state.detail || `closed with code ${e.code}`,
    });
  }

  #update(patch: Partial<NetState>): void {
    this.#state = { ...this.#state, ...patch };
    this.#emit();
  }

  #emit(): void {
    this.#events.state({ ...this.#state });
  }

  #updateSession(patch: Partial<SessionState>): void {
    if (this.#session === null) return;
    this.#session = { ...this.#session, ...patch };
    this.#events.session({ ...this.#session });
  }

  #sendBytes(channel: number, payload: Uint8Array): void {
    const ws = this.#link;
    if (ws === null) return;
    if (payload.length <= SPLIT_ABOVE) {
      const bytes = encodeMessageFrames(channel, payload);
      // The handshake's flight goes as one write (`#prove`).
      if (this.#flight !== null) this.#flight.push(bytes);
      else ws.send(bytes);
      return;
    }
    // A frame never spans WebSocket messages, but a message's frames may.
    for (let pos = 0; pos < payload.length; pos += MAX_FRAME_PAYLOAD) {
      const end = Math.min(pos + MAX_FRAME_PAYLOAD, payload.length);
      const out = new ByteWriter();
      encodeFrame({ channel, flags: end < payload.length ? FLAG_MORE : 0, payload: payload.subarray(pos, end) }, out);
      ws.send(out.finish());
    }
  }

  #send(message: ControlMessage): void {
    this.#sendBytes(Channel.control, encodeControl(message));
  }

  /** The `Proof` of `link`'s `Challenge`, and what goes with it, as one write (one WebSocket
   * message, one packet of a WebTransport stream where it fits): the `Hello` that waited for it
   * when the `Challenge` came first, the `Proof`, and the attachment the ticket names, which
   * goes right behind its proof, not a round trip later at `Welcome` (the edge reads it once the
   * proof has passed, and a proof that fails closes the connection unread: SWP §7). On a link
   * that loses packets, each write of its own was one more that could be lost. */
  #prove(link: Transport, issued: CheckedTicket, signature: Uint8Array | null): void {
    if (this.#proving === link) this.#proving = null;
    if (link !== this.#link) return;
    const hello = this.#hello;
    this.#hello = null;
    const flight: Uint8Array<ArrayBuffer>[] = [];
    this.#flight = flight;
    try {
      if (hello !== null) this.#send(hello);
      if (signature !== null) {
        this.#send({ type: 'Proof', signature });
        if (this.#issued === issued && this.#pending !== null) this.#attach(this.#pending);
      }
    } finally {
      this.#flight = null;
    }
    if (flight.length === 0) return;
    const bytes = new Uint8Array(flight.reduce((n, part) => n + part.length, 0));
    let at = 0;
    for (const part of flight) {
      bytes.set(part, at);
      at += part.length;
    }
    link.send(bytes);
  }

  #sendTerminal(message: TerminalMessage): void {
    if (this.#main === Channel.terminal) this.#sendBytes(Channel.terminal, encodeTerminal(message));
  }

  #busy(): boolean {
    return sessionBusy(this.#session?.status);
  }

  /** Launches `target` and opens a session on it. One at a time. */
  open(target: string, cols: number, rows: number): void {
    if (this.#busy()) return;
    this.#begin({ status: 'connecting', target }, { type: 'open', target, cols, rows });
  }

  /** Launches `target` and opens a desktop session on it: `Open` carries the target and the
   * egress, and for an rdp target the size, its scale and the keyboard layout
   * when it has them. */
  openDesktop(
    target: string,
    egress: Egress,
    size?: [number, number],
    keyboard?: KeyboardLayoutId,
    audio?: boolean,
    scale?: number,
  ): void {
    if (this.#busy()) return;
    this.#egress = egress;
    const pending: Pending = { type: 'open', target, cols: 0, rows: 0, desktop: true };
    if (size !== undefined) pending.size = size;
    if (keyboard !== undefined) pending.keyboard = keyboard;
    if (audio === true) pending.audio = true;
    if (scale !== undefined) pending.scale = scale;
    this.#begin({ status: 'connecting', target }, pending);
  }

  /** Whether the page can play Opus, and AAC-LC too (AAC passthrough): its
   * `Open` of an rdp target, and its every `Join` and `Resume`, then ask for sound. */
  askAudio(asked: boolean, aac = false): void {
    this.#audioAsked = asked;
    this.#audioAac = asked && aac;
  }

  /** The codecs of the gateway's video that the page decodes with WebCodecs: its desktop
   * `Open`s, and its every `Join` and `Resume`, then say so (`video`). */
  askVideo(codecs: readonly VideoCodec[]): void {
    this.#videoCodecs = [...codecs];
  }

  /** The `video` an attachment's message carries, once the page said what it decodes. */
  get #videoAsk(): { video?: VideoCodec[] } {
    return this.#videoCodecs === null ? {} : { video: [...this.#videoCodecs] };
  }

  /** The `audio` an attachment's message carries: `opus` when the page asks for sound, `aac` when it
   * plays AAC-LC as well. */
  get #audioAsk(): { audio?: AudioCodec } {
    if (!this.#audioAsked) return {};
    return { audio: this.#audioAac ? 'aac' : 'opus' };
  }

  /** The page's playout delay: `AudioDelay` on channel 2, while a desktop is
   * attached. */
  audioDelay(ms: number): void {
    if (this.#main === DISPLAY_CHANNEL) this.#sendBytes(Channel.feedback, encodeFeedback({ type: 'AudioDelay', ms }));
  }

  /** The test hook: discard every `n`-th channel-7 datagram received, before anything
   * else, as a lossy link would; 0 stops it. */
  dropAudioDatagrams(n: number): void {
    this.#dropAudioEvery = Math.max(0, Math.floor(n));
    this.#audioDatagrams = 0;
  }

  /** A desktop's pointer, from the controller: every `Pointer` of an
   * attachment numbered from 1. Motion (the buttons of the last one sent, and no wheel) goes as a
   * datagram where the transport takes one; presses, releases, wheel notches, a locked pointer's
   * relative motion, and everything over WSS, on the main stream. */
  pointer(pointer: PointerInput): void {
    const link = this.#link;
    if (this.#main !== DISPLAY_CHANNEL || link === null) return;
    const seq = ++this.#pointerSeq;
    const payload = encodeInput({ type: 'Pointer', ...pointer, seq });
    const motion = pointer.wheel === undefined && pointer.dx === undefined && pointer.buttons === this.#pointerButtons;
    this.#pointerButtons = pointer.buttons;
    const datagram = motion && link.sendDatagram(encodeDatagram(Channel.input, payload));
    if (!datagram) this.#sendBytes(Channel.input, payload);
    this.#events.pointerSent({
      seq,
      via: datagram ? 'datagram' : 'stream',
      buttons: pointer.buttons,
      wheel: pointer.wheel ?? null,
      at: performance.timeOrigin + performance.now(),
    });
  }

  /** A desktop's key, from the controller, with its key's scancode if it has one. */
  keysym(keysym: number, down: boolean, code: number | null = null): void {
    if (this.#main === DISPLAY_CHANNEL) {
      this.#sendBytes(Channel.input, encodeInput({ type: 'KeySym', keysym, down, ...(code === null ? {} : { code }) }));
    }
  }

  /** An RDP desktop's key, as a set-1 scancode, from the controller. */
  scancode(code: number, down: boolean): void {
    if (this.#main === DISPLAY_CHANNEL) {
      this.#sendBytes(Channel.input, encodeInput({ type: 'Scancode', code, down }));
    }
  }

  /** An RDP desktop's lock states, from the controller: channel 1's `Sync`. */
  sync(locks: number): void {
    if (this.#main === DISPLAY_CHANNEL) {
      this.#sendBytes(Channel.input, encodeInput({ type: 'Sync', locks }));
    }
  }

  /** The desktop the page now wants: channel 1's `Resize`, while a desktop
   * is attached. The page sends it only for a session it owns the size of; the edge passes the
   * controller's alone. */
  desktopResize(width: number, height: number, scale: number): void {
    if (this.#main === DISPLAY_CHANNEL) {
      this.#sendBytes(Channel.input, encodeInput({ type: 'Resize', width, height, scale }));
    }
  }

  /** The local clipboard's text, at a paste into a desktop: 1 byte to 1 MiB, which the page
   * has checked. */
  clipboardText(text: string): void {
    if (this.#main === DISPLAY_CHANNEL) {
      this.#sendBytes(Channel.clipboard, encodeClipboard({ type: 'Text', text }));
    }
  }

  /** The local clipboard's formats with HTML or an image (the rich clipboard), at a paste into
   * a desktop: a `Rich`, each format within its limit, which the page has checked. */
  clipboardRich(clip: ClipboardFormats): void {
    if (this.#main === DISPLAY_CHANNEL) {
      this.#sendBytes(Channel.clipboard, encodeClipboard({ type: 'Rich', ...clip }));
    }
  }

  /** The page's visibility changed: `Visibility` on channel 2 while a session is
   * attached, and after the next attachment otherwise. */
  visibility(state: VisibilityState): void {
    if (state === this.#visibility) return;
    this.#visibility = state;
    if (this.#main !== null) {
      this.#sendBytes(Channel.feedback, encodeFeedback({ type: 'Visibility', state }));
    }
  }

  /** Follow along: `FollowAlong` on channel 2 while a desktop is
   * attached, and after the next attachment while on. */
  followAlong(on: boolean): void {
    if (on === this.#follow) return;
    this.#follow = on;
    if (this.#main === DISPLAY_CHANNEL) this.#sendBytes(Channel.feedback, encodeFeedback({ type: 'FollowAlong', on }));
  }

  /** The page lost its picture: `Lost` on channel 2, while a desktop is attached. A
   * resume after it, or the next `Epoch`, starts the display stream again. */
  lost(): void {
    this.forgetDisplay();
    this.#restarts = true;
    if (this.#main === DISPLAY_CHANNEL) this.#sendBytes(Channel.feedback, encodeFeedback({ type: 'Lost' }));
  }

  /** The page's display state is gone: the next resume carries no `display_seq`. */
  forgetDisplay(): void {
    this.#displaySeq = 0;
  }

  /** How many messages of the display stream the page holds, for the test hook. */
  get displaySeq(): number {
    return this.#displaySeq;
  }

  /** The display worker presented passthrough frame `frame`: `Presented` on channel 2,
   * while a desktop is attached. */
  presented(frame: number): void {
    // A rects attachment's presents are the page's alone (the display worker reports every one).
    if (this.#egress !== 'passthrough') return;
    // Once a frame: a page shown again draws a frame it reported while hidden.
    if (frame <= this.#presentedSent) return;
    this.#presentedSent = frame;
    if (this.#main !== DISPLAY_CHANNEL) return;
    const presented = encodeFeedback({ type: 'Presented', frame });
    const held = this.#heldReceived;
    if (held !== null && frame >= held.frame) {
      // The frame's Received, held for this: both in one message, Received first.
      this.#heldReceived = null;
      clearTimeout(this.#heldTimer);
      this.#sendFeedback([this.#received(held), presented]);
      return;
    }
    this.#sendFeedback([presented]);
  }

  /** The display worker showed V frame `frame` `ms` after it arrived, as those before it for a
   * while: `VideoLate` on channel 2, while a desktop is attached. */
  videoLate(frame: number, ms: number): void {
    if (this.#main === DISPLAY_CHANNEL) this.#sendFeedback([encodeFeedback({ type: 'VideoLate', frame, ms })]);
  }

  /** Holds frame `frame`'s `Received` for its `Presented`, after sending the one held before. */
  #holdReceived(frame: number): void {
    this.#sendHeldReceived();
    this.#heldReceived = { frame, at: performance.now() };
    this.#heldTimer = setTimeout(() => this.#sendHeldReceived(), RECEIVED_HOLD_MS);
  }

  /** Sends the held `Received` alone, if there is one. */
  #sendHeldReceived(): void {
    const held = this.#heldReceived;
    if (held === null) return;
    this.#heldReceived = null;
    clearTimeout(this.#heldTimer);
    if (this.#main === DISPLAY_CHANNEL) this.#sendFeedback([this.#received(held)]);
  }

  /** A held `Received`'s payload, with how long it was held. */
  #received(held: { frame: number; at: number }): Uint8Array {
    const ms = Math.min(MAX_RECEIVED_HELD_MS, Math.round(performance.now() - held.at));
    return encodeFeedback({ type: 'Received', frame: held.frame, ...(ms > 0 ? { held_ms: ms } : {}) });
  }

  /** Feedback payloads in one WebSocket message (or one write on the main stream). */
  #sendFeedback(payloads: Uint8Array[]): void {
    const link = this.#link;
    if (link === null) return;
    const parts = payloads.map((p) => encodeMessageFrames(Channel.feedback, p));
    if (parts.length === 1) {
      link.send(parts[0]!);
      return;
    }
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let pos = 0;
    for (const p of parts) {
      out.set(p, pos);
      pos += p.length;
    }
    link.send(out);
  }

  /** The display worker found a broken display rule. */
  badDisplay(reason: string): void {
    this.#fail(CLOSE_PROTOCOL_ERROR, `bad display stream: ${reason}`);
  }

  /** Launches a join of a running session, and joins it as a viewer, with `egress` should it be
   * a desktop. */
  join(sessionId: string, egress: Egress): void {
    if (this.#busy()) return;
    this.#egress = egress;
    this.#begin({ status: 'connecting', target: sessionId, sessionId }, { type: 'join', sessionId });
  }

  #begin(session: SessionState, pending: Pending): void {
    this.#closing = false;
    this.#session = session;
    this.#viewerId = null;
    this.#lastSeq = 0;
    this.#stillAcks.reset();
    this.#resync = false;
    this.#events.session({ ...session });
    // Sent behind the new connection's `Proof`; cleared by the answer.
    this.#pending = pending;
    clearTimeout(this.#reconnectTimer);
    this.#attempt = 0;
    void this.#launch(pending);
  }

  #attach(pending: Pending): void {
    this.#sent = pending;
    switch (pending.type) {
      case 'open':
        if (pending.desktop === true) {
          this.#send({
            type: 'Open',
            target: pending.target,
            egress: this.#egress,
            ...(pending.size === undefined ? {} : { size: pending.size }),
            ...(pending.keyboard === undefined ? {} : { keyboard: pending.keyboard }),
            ...(pending.audio === true ? this.#audioAsk : {}),
            ...(pending.scale === undefined ? {} : { scale: pending.scale }),
            pack: 'zstd',
            ...this.#videoAsk,
          });
          break;
        }
        this.#send({
          type: 'Open',
          target: pending.target,
          cols: pending.cols,
          rows: pending.rows,
          ...(this.#appearance === null ? {} : { theme: this.#appearance.theme, cell_px: this.#appearance.cell_px }),
        });
        break;
      case 'join':
        this.#send({
          type: 'Join',
          session_id: pending.sessionId,
          egress: this.#egress,
          ...this.#audioAsk,
          pack: 'zstd',
          ...this.#videoAsk,
        });
        break;
      case 'resume':
        if (this.#session?.sessionId !== undefined && this.#viewerId !== null) {
          // A passthrough page whose picture is intact continues its display stream.
          const continues = this.#egress === 'passthrough' && this.#layout && this.#displaySeq > 0;
          this.#resumedFrom = continues ? this.#displaySeq : undefined;
          // A resume always starts with a diff for the page, whatever it holds.
          this.#stillAcks.reset();
          this.#send({
            type: 'Resume',
            session_id: this.#session.sessionId,
            viewer_id: this.#viewerId,
            last_seq: this.#resync ? 0 : this.#lastSeq,
            egress: this.#egress,
            ...(continues ? { display_seq: this.#displaySeq } : {}),
            ...this.#audioAsk,
            pack: 'zstd',
            ...this.#videoAsk,
          });
          this.#resync = false;
        }
        break;
    }
  }

  key(key: KeyInput): void {
    this.#sendTerminal({ type: 'Key', ...key });
  }

  mouse(mouse: MouseInput): void {
    this.#sendTerminal({ type: 'Mouse', ...mouse });
  }

  focus(focused: boolean): void {
    this.#sendTerminal({ type: 'Focus', focused });
  }

  /** The browser's look changed: the controller tells the gateway now (`Open` carries it). */
  appearance(appearance: AppearanceState): void {
    this.#appearance = appearance;
    this.#sendAppearance();
  }

  #sendAppearance(): void {
    if (this.#appearance !== null && this.#session?.role === 'controller' && this.#session.status === 'open') {
      this.#sendTerminal({ type: 'Appearance', theme: this.#appearance.theme, cell_px: this.#appearance.cell_px });
    }
  }

  /** Sends a paste, cut to the 1 MiB `Paste` limit, with its input number if it has one. */
  paste(text: string, seq: number | undefined): void {
    this.#sendTerminal({ type: 'Paste', text: truncateUtf8(text, MAX_PASTE), ...(seq === undefined ? {} : { seq }) });
  }

  resize(cols: number, rows: number): void {
    this.#sendTerminal({ type: 'Resize', cols, rows });
  }

  /** The emulator has applied diff `seq`. */
  ack(seq: number): void {
    this.#sendTerminal({ type: 'Ack', seq });
  }

  /** Answers the session's prompt of `round`, one answer per prompt; the session is then
   * connecting again until the target answers. */
  answer(round: number, answers: string[]): void {
    if (this.#session?.status !== 'prompt') return;
    this.#send({ type: 'AuthAnswer', round, answers });
    this.#updateSession({ status: 'connecting' });
  }

  /** Ends the session (or, for a viewer, leaves it). Once its `Open`, `Join` or `Resume` is on the
   * connection, `Close` follows it and the server answers `Closed`; a drop before that answer ends
   * the session here, without a resume. Before then (the ticket asked for, a transport connecting,
   * the handshake, or a resume's backoff) nothing of the attachment reached the session on this
   * connection, so the launch is given up: its ticket request is aborted, and the session is
   * closed at once. A resume given up leaves the server's slot to its linger. */
  close(): void {
    this.#dropEarly();
    if (!this.#busy()) return;
    // Its `Open`, `Join` or `Resume` goes behind the `Proof`, so before `Welcome` too.
    if (this.#link !== null && (this.#pending === null ? this.#issued === null : this.#sent === this.#pending)) {
      this.#closing = true;
      this.#send({ type: 'Close' });
      return;
    }
    this.#launches += 1;
    this.#dropAhead();
    this.#ticketAbort?.abort();
    this.#ticketAbort = null;
    clearTimeout(this.#reconnectTimer);
    this.#pending = null;
    this.#viewerId = null;
    const link = this.#link;
    if (link !== null || this.#race !== null) {
      // A transport still connecting or shaking hands, or the last session's idle one.
      this.#dropSocket();
      link?.close(1000);
      this.#update({ status: 'closed', version: null, detail: 'closed by the client' });
    }
    this.#closeHere();
  }

  /** The session is closed, as `Closed` with `client_closed` would close it. */
  #closeHere(): void {
    if (this.#session === null) return;
    const state: SessionState = { ...this.#session, status: 'closed' };
    delete state.error;
    this.#session = state;
    this.#events.session({ ...state });
  }

  /** Closes the connection as if the network dropped; the session resumes on a new one. */
  drop(): void {
    if (this.#link !== null) {
      this.#link.close();
    } else if (this.#race !== null) {
      // Still connecting: give up on it, as a WebSocket closed before it opened.
      this.#closed({ code: CLOSE_LOST, reason: '' });
    }
  }

  /** The emulator was replaced: drop the socket and resume from nothing, for a full diff. */
  resync(): void {
    this.#resync = true;
    this.#lastSeq = 0;
    this.#stillAcks.reset();
    this.drop();
  }

  #fail(code: number, detail: string): void {
    this.#update({ status: 'error', detail });
    this.#link?.close(code, detail.slice(0, 120));
  }

  /** The server's next frames. `bulk`: they came on a unidirectional stream of a WebTransport
   * session, whose order against the main stream's isn't known (README §3a). */
  #receive(frames: Frame[], bulk: boolean): void {
    this.#liveness?.received(performance.now());
    try {
      for (const frame of frames) {
        if (bulk && this.#main === null) {
          // Before the attachment's answer, a bulk frame waits for it; after `Closed`, it is
          // dropped. Neither is a protocol error.
          if (this.#pending !== null && !this.#hold(frame)) return;
          continue;
        }
        if (!this.#frame(frame)) return;
      }
    } catch (e) {
      if (!(e instanceof DecodeError)) throw e;
      this.#fail(CLOSE_PROTOCOL_ERROR, `bad SWP from the server: ${e.code}`);
    }
  }

  /** Keeps a bulk frame for the attachment; false if that is more than a client keeps. */
  #hold(frame: Frame): boolean {
    this.#heldBytes += frame.payload.length;
    if (this.#heldBytes > HELD_BULK_LIMIT) {
      this.#fail(CLOSE_PROTOCOL_ERROR, 'too much on a bulk stream before the attachment');
      return false;
    }
    this.#held.push(frame);
    return true;
  }

  /** One frame, on its channel; false if the connection failed on it. */
  #frame(frame: Frame): boolean {
    if (frame.channel === Channel.control) {
      const payload = this.#control.push(frame);
      if (payload !== null) this.#handle(payload);
    } else if (frame.channel === Channel.terminal && this.#main === Channel.terminal) {
      const payload = this.#terminal.push(frame);
      if (payload !== null) this.#handleTerminal(payload);
    } else if (frame.channel === DISPLAY_CHANNEL && this.#main === DISPLAY_CHANNEL) {
      this.#quiet = false;
      const payload = this.#display.push(frame);
      if (payload !== null) {
        this.#counted(payload);
        this.#events.display(ownBuffer(payload));
      }
    } else if (frame.channel === VIDEO_CHANNEL && this.#main === DISPLAY_CHANNEL) {
      this.#quiet = false;
      const payload = this.#video.push(frame);
      if (payload !== null) {
        // The slot went to V: its passthrough stream, if any, is over.
        const type = payload.length > 0 ? decodeVarint(payload)[0] : 0;
        if (type === VideoMsgType.VideoConfig) this.#displaySeq = 0;
        if (type === VideoMsgType.VideoFrame) this.#videoReceived(payload);
        this.#events.video(ownBuffer(payload));
      }
    } else if (frame.channel === Channel.cursor && this.#main === DISPLAY_CHANNEL) {
      this.#quiet = false;
      const payload = this.#cursor.push(frame);
      if (payload !== null) this.#handleCursor(payload);
    } else if (frame.channel === Channel.input && this.#main === DISPLAY_CHANNEL) {
      const payload = this.#input.push(frame);
      if (payload !== null) this.#handleInput(payload);
    } else if (frame.channel === Channel.clipboard && this.#main === DISPLAY_CHANNEL) {
      const payload = this.#clipboard.push(frame);
      if (payload !== null) this.#handleClipboard(payload);
    } else if (frame.channel === Channel.audio && this.#main === DISPLAY_CHANNEL) {
      const payload = this.#audio.push(frame);
      if (payload !== null) this.#handleAudio(payload);
    } else {
      this.#fail(CLOSE_PROTOCOL_ERROR, `the server used channel ${frame.channel}, which isn't open`);
      return false;
    }
    return this.#link !== null;
  }

  /** A channel-7 message from the stream: one that fails to decode is a protocol error,
   * and an unknown type is ignored. Its bytes count as the frame's whole. */
  #handleAudio(payload: Uint8Array): void {
    let frame: AudioMessage;
    try {
      frame = decodeAudio(payload);
    } catch (e) {
      if (e instanceof DecodeError && e.code === 'unknown_message_type') return;
      throw e;
    }
    this.#events.audio(frame, false, encodedMessageLength(Channel.audio, payload.length));
  }

  /** A datagram's frame: the transport checked its form and channel. One
   * outside a desktop attachment is dropped; one that isn't an `OpusFrame` or `AacFrame` faults the connection. */
  #datagram(frame: Frame): void {
    if (this.#dropAudioEvery > 0 && ++this.#audioDatagrams % this.#dropAudioEvery === 0) return;
    if (this.#main !== DISPLAY_CHANNEL) return;
    let message: AudioMessage;
    try {
      message = decodeAudio(frame.payload);
    } catch (e) {
      if (!(e instanceof DecodeError)) throw e;
      this.#fail(CLOSE_PROTOCOL_ERROR, `bad datagram: ${e.code}`);
      return;
    }
    this.#events.audio(message, true, encodedMessageLength(Channel.audio, frame.payload.length));
  }

  /** An access unit arrived whole: its `VideoReceived`, with the time on the page's clock,
   * at once, for the server's rate control. Its frame is the message's first field (tag 1); one
   * without it is the display worker's to refuse. */
  #videoReceived(payload: Uint8Array): void {
    const at = performance.now();
    for (const [tag, raw] of readMessage(payload)[1]) {
      if (tag !== 1) continue;
      const frame = uint(raw);
      if (frame >= 1) {
        this.#sendFeedback([encodeFeedback({ type: 'VideoReceived', frame, at_us: Math.round(at * 1000) })]);
      }
      return;
    }
  }

  /** Counts a display message in the passthrough stream: every
   * message, from the stream's first `Epoch` as message 1. A later `Epoch` is one more, not a new
   * count, but for the first after a `Lost`, which is message 1 again; the count is 0 again at a
   * `begin` that doesn't continue, at a `VideoConfig`, and when the page forgets its display. A layout epoch's `FrameEnd` sends `Received` as it arrives,
   * before the display worker has it, and so does a passthrough attachment's single-surface one (a vnc primary's). */
  #counted(payload: Uint8Array): void {
    const [type] = decodeVarint(payload);
    if (type === DisplayMsgType.Epoch && this.#restarts) {
      this.#restarts = false;
      this.#displaySeq = 0;
    }
    // (A `Packed` of many is as many messages as it says: none of them is one read here.)
    const packed = type === DisplayMsgType.Packed ? decodeDisplay(payload) : null;
    this.#displaySeq += packed?.type === 'Packed' ? (packed.count ?? 1) : 1;
    if (type === DisplayMsgType.Epoch) {
      this.#layout = false;
      return;
    }
    if (type === DisplayMsgType.Layout) this.#layout = true;
    if (type === DisplayMsgType.FrameEnd && (this.#layout || this.#egress === 'passthrough')) {
      const m = decodeDisplay(payload);
      if (m.type === 'FrameEnd') this.#holdReceived(m.frame);
    }
  }

  #opened(
    sessionId: string,
    viewerId: string | null,
    role: Role,
    channel: number,
    continues = false,
    recording?: string,
  ): void {
    if (this.#session === null || this.#pending === null) {
      this.#fail(CLOSE_PROTOCOL_ERROR, 'an unexpected attach');
      return;
    }
    // The main channel: 3 is a terminal, 16 a desktop, and anything else a protocol error.
    if (channel !== Channel.terminal && channel !== DISPLAY_CHANNEL) {
      this.#fail(CLOSE_PROTOCOL_ERROR, `a session on channel ${channel}`);
      return;
    }
    this.#pending = null;
    this.#main = channel;
    this.#attempt = 0;
    // Each attachment numbers its Pointers from 1, and holds no button.
    this.#pointerSeq = 0;
    this.#pointerButtons = 0;
    if (viewerId !== null) this.#viewerId = viewerId;
    if (channel === DISPLAY_CHANNEL) {
      // A stream that starts again counts from its Epoch.
      if (!continues) {
        this.#displaySeq = 0;
        this.#layout = false;
        this.#presentedSent = 0;
      }
      // A stills attachment's channel 17 carries stills alone (video rule 6).
      // A passthrough asker's single-surface stream is a vnc passthrough primary's.
      this.#events.displayEdge('begin', continues, this.#egress === 'stills', this.#egress === 'passthrough');
    }
    if (this.#visibility !== 'visible') {
      this.#sendBytes(Channel.feedback, encodeFeedback({ type: 'Visibility', state: this.#visibility }));
    }
    // Every attachment starts off: the server hears Follow along again.
    if (this.#follow && channel === DISPLAY_CHANNEL) this.#sendBytes(Channel.feedback, encodeFeedback({ type: 'FollowAlong', on: true }));
    // A new attachment's participant list starts again.
    const patch: Partial<SessionState> = {
      status: 'open',
      sessionId,
      role,
      desktop: channel === DISPLAY_CHANNEL,
      watchers: undefined,
    };
    if (this.#viewerId !== null) patch.viewerId = this.#viewerId;
    if (recording !== undefined) patch.recording = recording;
    this.#quiet = true;
    this.#updateSession(patch);
    // What the bulk streams brought before this answer, now that their channels are open.
    const held = this.#held;
    this.#held = [];
    this.#heldBytes = 0;
    try {
      for (const frame of held) {
        if (!this.#frame(frame)) return;
      }
    } catch (e) {
      if (!(e instanceof DecodeError)) throw e;
      this.#fail(CLOSE_PROTOCOL_ERROR, `bad SWP from the server: ${e.code}`);
    }
  }

  #handle(payload: Uint8Array): void {
    let message: ControlMessage;
    try {
      message = decodeControl(payload);
    } catch (e) {
      if (e instanceof DecodeError && e.code === 'unknown_message_type') return;
      throw e;
    }
    switch (message.type) {
      case 'Challenge': {
        const issued = this.#issued;
        const ws = this.#link;
        if (issued === null || ws === null) {
          this.#fail(CLOSE_PROTOCOL_ERROR, 'an unexpected Challenge');
          return;
        }
        // The proof names the transport this connection is on: the edge refuses any other.
        this.#proving = ws;
        void popInput(message.nonce, issued.ticket, issued.edge, ws.name)
          .then((input) => signPop(this.#keys.privateKey, input))
          .then(
            (signature) => this.#prove(ws, issued, signature),
            (e: unknown) => {
              // No proof: a `Hello` that waited for it goes alone, and the edge's deadline ends it.
              this.#prove(ws, issued, null);
              throw e;
            },
          );
        break;
      }
      case 'Welcome':
        if (this.#issued === null || (this.#state.status !== 'connecting' && this.#state.status !== 'reconnecting')) {
          this.#fail(CLOSE_PROTOCOL_ERROR, 'a second Welcome');
          return;
        }
        this.#issued = null;
        this.#heartbeatMs = message.heartbeat_ms;
        this.#startLiveness();
        this.#startRttProbes();
        this.#update({ status: 'connected', version: message.version, detail: '' });
        // Sent behind the `Proof`, unless it began since.
        if (this.#pending !== null && this.#sent !== this.#pending) this.#attach(this.#pending);
        break;
      case 'Ping':
        this.#send({ type: 'Pong', nonce: message.nonce });
        // The client's own probe goes with its answer when one is nearly due: one packet for
        // the server to wake for each heartbeat, not two.
        if (performance.now() - this.#probedAt >= RTT_PROBE_MS * 0.75) this.#probe?.();
        break;
      case 'Pong':
        this.#pong(message.nonce);
        break;
      case 'Error':
        if (this.#issued !== null) {
          // Before Welcome: the handshake was refused, and the close follows.
          this.#refusal = message.code;
          break;
        }
        if (BENIGN_ERRORS.has(message.code)) break;
        if (this.#pending !== null && this.#session !== null) {
          // A refused Open, Join or Resume fails the session; the connection stays open.
          this.#pending = null;
          const presented = presentedIn(message.code, message.message);
          const unsupported = unsupportedIn(message.code, message.message);
          const unreachable = unreachableIn(message.code, message.message);
          const redirect = redirectIn(message.code, message.message);
          const proxmox = proxmoxIn(message.code, message.message);
          this.#updateSession({
            status: 'error',
            error: message.code,
            ...(presented === null ? {} : { presented }),
            ...(unsupported === null ? {} : { unsupported }),
            ...(unreachable === null ? {} : { unreachable }),
            ...(redirect === null ? {} : { redirect }),
            ...(proxmox === null ? {} : { proxmox }),
          });
        } else {
          this.#update({ status: 'error', detail: `server error: ${message.code}` });
        }
        break;
      case 'AuthPrompt': {
        // An opener's, or a join's that opens a tty job's watch session.
        if ((this.#pending?.type !== 'open' && this.#pending?.type !== 'join') || this.#session === null) {
          this.#fail(CLOSE_PROTOCOL_ERROR, 'an unexpected AuthPrompt');
          return;
        }
        const prompt: PromptState = {
          round: message.round,
          prompts: message.prompts.map((text, i) => ({ text, echo: message.echo[i] === 1 })),
        };
        if (message.name !== undefined) prompt.name = message.name;
        if (message.instruction !== undefined) prompt.instruction = message.instruction;
        this.#updateSession({ status: 'prompt' });
        this.#events.prompt(prompt);
        break;
      }
      case 'Opened':
        this.#opened(message.session_id, message.viewer_id, 'controller', message.channel);
        break;
      case 'Joined':
        this.#opened(message.session_id, message.viewer_id, message.role, message.channel, false, message.recording);
        break;
      case 'Resumed': {
        // The echo must be the Resume's: the stream continues after it, or starts again.
        const continues = message.display_seq !== undefined;
        if (continues && message.display_seq !== this.#resumedFrom) {
          this.#fail(CLOSE_PROTOCOL_ERROR, 'a Resumed whose display_seq the Resume didn\'t carry');
          return;
        }
        this.#opened(message.session_id, null, message.role, message.channel, continues);
        // The gateway may have missed a change of look while the connection was down.
        this.#sendAppearance();
        break;
      }
      case 'Closed':
        if (this.#session === null || !this.#busy()) {
          this.#fail(CLOSE_PROTOCOL_ERROR, 'an unexpected Closed');
          return;
        }
        this.#detach();
        this.#viewerId = null;
        this.#resetChannels();
        this.#session = closedState(this.#session, message);
        this.#events.session({ ...this.#session });
        break;
      // A watched agent's session: its lease, and this page's role under it.
      case 'Lease':
        if (this.#session === null || this.#session.status !== 'open') {
          this.#fail(CLOSE_PROTOCOL_ERROR, 'an unexpected Lease');
          return;
        }
        this.#updateSession({
          lease: message.state,
          role: message.role,
          // The agent's open request, if the newest Lease has one.
          leaseRequest: leaseRequest(message) ?? undefined,
        });
        break;
      // The session's participant list.
      case 'Watchers': {
        if (this.#session === null || this.#session.status !== 'open') {
          this.#fail(CLOSE_PROTOCOL_ERROR, 'an unexpected Watchers');
          return;
        }
        const { type: _, ...watchers } = message;
        this.#updateSession({ watchers: { ...watchers, withAttachment: this.#quiet } });
        break;
      }
      // The session's files: for the page, whatever the state (a transfer ends with the session).
      case 'FilesCopied':
      case 'FilesGone':
      case 'FilesWanted':
      case 'TransferChanged':
      case 'FilesChanged':
      case 'FileNotice':
        this.#events.files(message);
        break;
      // A watched desktop's agent's marks.
      case 'Marks':
        if (this.#session === null || this.#session.status !== 'open') {
          this.#fail(CLOSE_PROTOCOL_ERROR, 'an unexpected Marks');
          return;
        }
        this.#updateSession({ marks: message });
        break;
      case 'Hello':
      case 'Open':
      case 'Close':
      case 'Join':
      case 'Resume':
      case 'Proof':
      case 'AuthAnswer':
        this.#fail(CLOSE_PROTOCOL_ERROR, `the server sent ${message.type}`);
        break;
    }
  }

  #handleTerminal(payload: Uint8Array): void {
    let message: TerminalMessage;
    try {
      message = decodeTerminal(payload);
    } catch (e) {
      this.#quiet = false;
      if (e instanceof DecodeError && e.code === 'unknown_message_type') return;
      throw e;
    }
    // A terminal's `Modes` comes with its attachment, before the `Watchers` that does (the server
    // sends it first, before any diff): it doesn't end the quiet. Anything else does.
    if (message.type !== 'Modes') this.#quiet = false;
    switch (message.type) {
      case 'Diff':
        this.#lastSeq = message.seq;
        // An ack that comes alone while no prediction is shown changes nothing the page has:
        // it is acknowledged here, and held for the next diff that goes there, or a second
        // (still-ack.ts).
        const held = this.#stillAcks.take(message);
        if (held === null) {
          this.ack(message.seq);
          break;
        }
        this.#events.diff(message, held);
        break;
      case 'Modes': {
        const { type: _, ...modes } = message;
        this.#events.modes(modes);
        break;
      }
      case 'Notice': {
        const { type: _, ...notice } = message;
        this.#events.notice(notice);
        break;
      }
      case 'Clipboard':
        this.#events.clipboard(message.text);
        break;
      default:
        this.#fail(CLOSE_PROTOCOL_ERROR, `the server sent ${message.type}`);
    }
  }

  #handleCursor(payload: Uint8Array): void {
    try {
      const message = decodeCursor(payload);
      if (message.type === 'CursorPosition') {
        this.#events.cursorPosition(message.x, message.y);
        return;
      }
      if (message.type === 'Act') {
        this.#events.act(message);
        return;
      }
      const { type: _, ...cursor } = message;
      this.#events.cursor(cursor);
    } catch (e) {
      if (e instanceof DecodeError && e.code === 'unknown_message_type') return;
      throw e;
    }
  }

  /** A desktop's clipboard message: what was copied on the target, text or every format. */
  #handleClipboard(payload: Uint8Array): void {
    try {
      const m = decodeClipboard(payload);
      const { type: _, ...clip } = m;
      this.#events.desktopClipboard(clip);
    } catch (e) {
      if (e instanceof DecodeError && e.code === 'unknown_message_type') return;
      throw e;
    }
  }

  #handleInput(payload: Uint8Array): void {
    let message;
    try {
      message = decodeInput(payload);
    } catch (e) {
      if (e instanceof DecodeError && e.code === 'unknown_message_type') return;
      throw e;
    }
    if (message.type !== 'Notice') {
      this.#fail(CLOSE_PROTOCOL_ERROR, `the server sent ${message.type}`);
      return;
    }
    const { type: _, ...notice } = message;
    this.#events.notice(notice);
  }

  #startLiveness(): void {
    clearInterval(this.#livenessTimer);
    this.#liveness = null;
    if (this.#heartbeatMs <= 0) return;
    const liveness = new Liveness(this.#heartbeatMs, performance.now());
    this.#liveness = liveness;
    this.#livenessTimer = setInterval(() => {
      if (liveness.gone(performance.now())) {
        clearInterval(this.#livenessTimer);
        // A dead link is a drop: the close handler reconnects.
        this.#link?.close(CLOSE_HEARTBEAT_TIMEOUT, 'heartbeat timeout');
      }
    }, livenessLookMs(this.#heartbeatMs));
  }

  #startRttProbes(): void {
    clearInterval(this.#rttTimer);
    const probe = () => {
      this.#pingNonce += 1;
      this.#probedAt = performance.now();
      this.#pings.set(this.#pingNonce, this.#probedAt);
      this.#send({ type: 'Ping', nonce: this.#pingNonce });
    };
    this.#probe = probe;
    probe();
    // The timer's probe goes only when none went with an answer to the server's `Ping`
    // (above): a server whose heartbeat is slower than the probes, or off.
    this.#rttTimer = setInterval(() => {
      if (performance.now() - this.#probedAt >= RTT_PROBE_MS - 50) probe();
    }, RTT_PROBE_MS);
  }

  /** A `Pong` for one of the client's pings: a round-trip sample. */
  #pong(nonce: number): void {
    const sent = this.#pings.get(nonce);
    if (sent === undefined) return;
    this.#pings.delete(nonce);
    const sample = performance.now() - sent;
    this.#srtt = this.#srtt === null ? sample : this.#srtt + SRTT_GAIN * (sample - this.#srtt);
    this.#events.rtt(this.#srtt);
    // After the page has the round trip: whether it could show predictions now (still-ack.ts).
    this.#stillAcks.srtt(this.#srtt);
  }

  /** Stops reconnecting (the worker is going away). */
  dispose(): void {
    this.#dropAhead();
    this.#ticketAbort?.abort();
    this.#ticketAbort = null;
    clearTimeout(this.#reconnectTimer);
    clearInterval(this.#livenessTimer);
    clearInterval(this.#rttTimer);
    this.#race?.cancel();
    this.#race = null;
    this.#link?.close();
  }
}
