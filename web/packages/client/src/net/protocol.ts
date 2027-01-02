// Messages between the main thread and the net worker.

import type { DiffFields, HeldAck } from './still-ack.ts';
import type { NetAudioStats } from '../audio/protocol.ts';
import type { ClipboardFormats } from '../clipboard.ts';
import type { DialAhead, TicketRequest } from './tickets.ts';
import type { TransportMode, TransportName } from './transport.ts';
import type {
  Appearance,
  CursorShape,
  Egress,
  KeyboardLayoutId,
  Key,
  LeaseRequest,
  LeaseState,
  Modes,
  Mouse,
  VisibilityState,
  Notice,
  Pointer,
  Role,
  Marks,
  Act,
  VideoCodec,
  FilesMessage,
} from '../swp/index.ts';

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
export function sessionBusy(status: SessionStatus | undefined): boolean {
  return status === 'connecting' || status === 'prompt' || status === 'open';
}

/** A round of the target's questions, as `AuthPrompt` carries it: the text is the target's. */
export interface PromptState {
  round: number;
  name?: string;
  instruction?: string;
  /** Each prompt, and whether its answer may be shown as it is typed. */
  prompts: { text: string; echo: boolean }[];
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
  | { type: 'init'; keys: CryptoKeyPair; ring?: SharedArrayBuffer; transport: TransportMode; dialAhead?: string | DialAhead | null | undefined }
  /** The page's answer to the worker's `ticket` request `id`: the host's
   * ticket, or its failure: a `TicketError`'s code, or null for any other failure. */
  | { type: 'ticket'; id: number; ticket: unknown; error: { code: string | null; message: string } | null }
  | { type: 'open'; target: string; cols: number; rows: number }
  /** An `open` or `openDesktop` of `target` follows: its ticket is asked, and its connection
   * dialed, now (`SwpConnection.launchAhead`). */
  | { type: 'launchAhead'; target: string }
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
  | { type: 'audioPort'; port: MessagePort }
  /** Whether the page can play Opus (the worker checks its own `AudioDecoder` too), and
   * (AAC passthrough) AAC-LC as well. */
  | { type: 'audioAsk'; asked: boolean; aac?: boolean }
  /** The codecs of the gateway's video that the page decodes: `video` on its desktop `Open`s,
   * and on every `Join` and `Resume`. */
  | { type: 'videoAsk'; codecs: VideoCodec[] }
  /** The audio context's output latency, in ms, for `AudioDelay`. */
  | { type: 'audioLatency'; ms: number }
  /** A test hook: discard every n-th channel-7 datagram received; 0 stops it. */
  | { type: 'dropAudioDatagrams'; n: number }
  /** The port to the display worker: channel-16 and channel-17 payloads go there
   * (display/protocol.ts). */
  | { type: 'displayPort'; port: MessagePort }
  /** A desktop's pointer and keys, for channel 1. */
  | { type: 'pointer'; pointer: PointerInput }
  /** `code`: the key's set-1 scancode, or null (composed text, a key with none). */
  | { type: 'keysym'; keysym: number; down: boolean; code: number | null }
  /** An RDP desktop's keys in physical mode: set-1 scancodes. */
  | { type: 'scancode'; code: number; down: boolean }
  /** An RDP desktop's lock states: channel 1's `Sync`. */
  | { type: 'sync'; locks: number }
  /** The desktop the page that owns its size now wants: channel 1's `Resize`. */
  | { type: 'desktopResize'; width: number; height: number; scale: number }
  /** The local clipboard's text, at a paste into a desktop: channel 6's `Text`. */
  | { type: 'clipboardText'; text: string }
  /** The local clipboard's formats with HTML or an image (the rich clipboard): channel 6's
   * `Rich`. */
  | { type: 'clipboardRich'; clip: ClipboardFormats }
  /** The display worker found a broken display rule: the connection closes with 4000. */
  | { type: 'badDisplay'; reason: string }
  /** Joins a session; `egress` goes with the `Join` and every `Resume` after it. */
  | { type: 'join'; sessionId: string; egress: Egress }
  | { type: 'key'; key: KeyInput }
  | { type: 'mouse'; mouse: MouseInput }
  | { type: 'focus'; focused: boolean }
  /** The controller sends it now (if attached) and after each resume; `Open` carries it. */
  | { type: 'appearance'; appearance: AppearanceState }
  | { type: 'paste'; text: string; seq?: number }
  | { type: 'resize'; cols: number; rows: number }
  /** The diff `seq` is in the emulator. */
  | { type: 'ack'; seq: number }
  | { type: 'close' }
  /** The answers to round `round`'s prompts, in order. */
  | { type: 'answer'; round: number; answers: string[] }
  /** Close the socket as if the network dropped; the worker resumes. With `fresh`, the
   * resume carries no `display_seq`, so the display stream starts again. */
  | { type: 'drop'; fresh?: boolean }
  /** The page's lifecycle: its visibility, and a lost picture. */
  | { type: 'visibility'; state: VisibilityState }
  | { type: 'lost' }
  /** Follow along: a watcher's pace for the agent, sent after each
   * resume while on. */
  | { type: 'followAlong'; on: boolean }
  /** The emulator was replaced: resume from nothing (`last_seq` 0), for a full diff. */
  | { type: 'resync' };

/** A `Diff` for the main thread's emulator. */
export type DiffUpdate = DiffFields;

/** Worker → main thread. */
export type FromWorker =
  | { type: 'state'; state: NetState }
  | { type: 'session'; state: SessionState }
  /** `acks`: the `echo_ack`s the worker held meanwhile (still-ack.ts), each with when it came:
   * judged before the diff is applied, as of then. */
  | { type: 'diff'; diff: DiffUpdate; acks?: HeldAck[] }
  /** `echo_ack`s the worker held, with no diff to go ahead of: their hold ran out, or
   * predictions are shown again. */
  | { type: 'echoAcks'; acks: HeldAck[] }
  | { type: 'modes'; modes: ModesState }
  | { type: 'notice'; notice: NoticeState }
  /** What the session's files have to say (control types 21 to 26). */
  | { type: 'files'; message: FilesMessage }
  | { type: 'clipboard'; text: string }
  /** What was copied on a desktop's target (channel 6's `Text` or `Rich`): the
   * controller's alone. */
  | { type: 'desktopClipboard'; clip: ClipboardFormats }
  /** A round of the target's keyboard-interactive prompts, for the session's opener. */
  | { type: 'prompt'; prompt: PromptState }
  /** The smoothed round trip of the client's own pings (RFC 6298), in milliseconds. */
  | { type: 'rtt'; srtt_ms: number }
  /** A desktop's cursor shape (channel 4). */
  | { type: 'cursor'; cursor: CursorState }
  /** Where a desktop's pointer is (channel 4's `CursorPosition`). */
  | { type: 'cursorPosition'; x: number; y: number }
  /** What a watched agent just did (channel 4's `Act`). */
  | { type: 'act'; act: Act }
  /** A `Pointer` the page sent, for the test hook. */
  | { type: 'pointerSent'; sent: PointerSent }
  /** The sound's counts: at an attachment's first frame (`first`), then at most every
   * 200 ms. Whether the worker asked for sound. */
  | { type: 'audio'; stats: NetAudioStats; first: boolean }
  | { type: 'audioAsked'; asked: boolean }
  /** Asks the page's ticket source for a ticket; the page answers with a
   * `ticket` message of the same `id`. */
  | { type: 'ticketRequest'; id: number; request: TicketRequest }
  /** The request `id` was replaced or the connection went: the page aborts its source's signal. */
  | { type: 'ticketAbort'; id: number };

/** What the worker posts: a message with its number, or a wake when the ring holds new ones. */
export type Posted = { seq: number; message: FromWorker } | { wake: true };
