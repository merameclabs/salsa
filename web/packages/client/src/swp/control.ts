// Control-channel (channel 0) messages. Field names are the wire names, as in the golden
// vectors.

import { DecodeError } from './errors.ts';
import { FilesMsgType, type FilesMessage, readFilesMessage, writeFilesMessage } from './files.ts';
import {
  MessageWriter,
  bool,
  bytes,
  collect,
  positive,
  ranged,
  readMessage,
  required,
  string,
  strings,
  uint,
  uints,
  utf8Length,
} from './message.ts';
import { cellPxValue, themeValue } from './terminal.ts';
import { type VideoCodec, validVideoCodecs } from './video.ts';

export const MsgType = {
  Hello: 1,
  Welcome: 2,
  Ping: 3,
  Pong: 4,
  Error: 5,
  Open: 6,
  Opened: 7,
  Close: 8,
  Closed: 9,
  Join: 10,
  Joined: 11,
  Resume: 12,
  Resumed: 13,
  Challenge: 14,
  Proof: 15,
  AuthPrompt: 16,
  AuthAnswer: 17,
  Lease: 18,
  Watchers: 19,
  Marks: 20,
  ...FilesMsgType,
} as const;

export const MAX_USER_AGENT = 256;
/** The longest `Hello.ticket`, in bytes. */
export const MAX_TICKET = 4096;
/** `Challenge.nonce` and `Proof.signature` are exactly these lengths. */
export const NONCE_LEN = 32;
export const SIGNATURE_LEN = 64;
/** The largest `Open.cols` and `Open.rows`; both are at least 1. */
export const MAX_TERMINAL_SIZE = 1000;
/** The most prompts in an AuthPrompt, and answers in an AuthAnswer. */
export const MAX_AUTH_PROMPTS = 8;
/** The longest prompt and answer, in bytes. */
export const MAX_PROMPT_BYTES = 1024;
export const MAX_ANSWER_BYTES = 1024;
/** The longest AuthPrompt name and instruction, in bytes. */
export const MAX_AUTH_NAME_BYTES = 256;
export const MAX_AUTH_INSTRUCTION_BYTES = 4096;

export const CLOSE_REASONS = [
  'exit',
  'client_closed',
  'adapter_failed',
  'target_closed',
  // An RDP host ended the session because its account signed in from somewhere else.
  'signed_in_elsewhere',
  'recording_failed',
  'display_failed',
  'display_lost',
  // The server ended the session: the person's access was revoked.
  'revoked',
  // The access sweep: the session's opener may no longer use its target (a role taken from the
  // person or the target).
  'access_revoked',
  // The access sweep, or the removal itself: an admin removed the session's target.
  'target_removed',
  // Live sessions and the audit log: an admin ended the session from the live sessions' list.
  'ended_by_admin',
  // The outage model: the server couldn't read its store's kill log for too long.
  'store_lost',
  // The node that held the session is gone.
  'node_lost',
  'error',
] as const;
export type CloseReason = (typeof CLOSE_REASONS)[number];

/** How a desktop session's picture reaches a viewer: `v` on channel 17, the
 * default, `rects` on channel 16, `passthrough`, the target's own display stream on
 * channel 16, decoded by the client: an `Open` of an rdp target only, or `stills`,
 * JPEGs on channel 17 at most twice a second: a `Join` or `Resume` only. */
export const EGRESSES = ['v', 'rects', 'passthrough', 'stills'] as const;
export type Egress = (typeof EGRESSES)[number];

export const ROLES = ['controller', 'viewer'] as const;
export type Role = (typeof ROLES)[number];

export const CLIENT_MODES = ['desktop', 'basic', 'lite'] as const;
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
export const PACKS = ['zstd'] as const;
export type Pack = (typeof PACKS)[number];

/** The audio a viewer plays (`Open`, `Join` and `Resume`'s `audio`): Opus, or `aac`, AAC-LC
 * passed through from the host as well as Opus. */
export const AUDIO_CODECS = ['opus', 'aac'] as const;
export type AudioCodec = (typeof AUDIO_CODECS)[number];

/** `Open.keyboard`'s ids, in the page's order. `web/packages/client/src/layouts.ts`
 * names them. */
export const KEYBOARD_LAYOUTS = ['us', 'gb', 'de', 'fr', 'es', 'it', 'se', 'jp'] as const;
export type KeyboardLayoutId = (typeof KEYBOARD_LAYOUTS)[number];

/** `Open.size`'s smallest side. */
export const MIN_DESKTOP_SIDE = 200;
/** `Open.size`'s largest side. */
export const MAX_DESKTOP_SIDE = 8192;
/** `Open.scale`'s and `Resize.scale`'s smallest value: RDP's `DesktopScaleFactor`, in
 * percent. */
export const MIN_DESKTOP_SCALE = 100;
/** `Open.scale`'s and `Resize.scale`'s largest value. */
export const MAX_DESKTOP_SCALE = 500;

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
export const LEASE_STATES = ['agent', 'paused', 'person'] as const;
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
export const REQUEST_KINDS = ['captcha', '2fa', 'login', 'approval', 'other'] as const;
export type RequestKind = (typeof REQUEST_KINDS)[number];

/** An agent's open request for a person, as a `Lease` carries it. */
export interface LeaseRequest {
  kind: RequestKind;
  reason: string;
}

/** `m`'s request: its `request` and `reason`, or null when it has none. */
export function leaseRequest(m: Lease): LeaseRequest | null {
  return m.request !== undefined && m.reason !== undefined ? { kind: m.request, reason: m.reason } : null;
}

/** `Lease.reason`'s most bytes. */
export const MAX_REQUEST_REASON_BYTES = 500;

/** `Watchers.numbers`' most entries, and a name's most bytes. */
export const MAX_WATCHERS_LISTED = 64;
export const MAX_WATCHER_NAME_BYTES = 256;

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
export const MARK_KINDS = ['point', 'box', 'circle', 'note'] as const;
export type MarkKind = (typeof MARK_KINDS)[number];

/** `Marks`' most marks. */
export const MAX_MARKS = 16;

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

export type ControlMessage =
  | Hello
  | Welcome
  | Ping
  | Pong
  | ErrorMessage
  | Open
  | Opened
  | Close
  | Closed
  | Join
  | Joined
  | Resume
  | Resumed
  | Challenge
  | Proof
  | AuthPrompt
  | AuthAnswer
  | Lease
  | Watchers
  | Marks
  | FilesMessage;

export function encodeControl(m: ControlMessage): Uint8Array {
  const w = new MessageWriter(MsgType[m.type]);
  switch (m.type) {
    case 'Hello':
      w.uints(1, m.versions).string(2, m.client_mode);
      if (m.user_agent !== undefined) w.string(3, m.user_agent);
      if (m.ticket !== undefined) w.string(4, m.ticket);
      if (m.video_received === true) w.bool(5, true);
      if (m.exact === true) w.bool(6, true);
      if (m.screen === true) w.bool(7, true);
      if (m.packed_many === true) w.bool(8, true);
      if (m.exact_zstd === true) w.bool(9, true);
      break;
    case 'Welcome':
      w.uint(1, m.version).string(2, m.connection_id).string(3, m.server_version).uint(4, m.heartbeat_ms);
      break;
    case 'Ping':
    case 'Pong':
      w.uint(1, m.nonce);
      break;
    case 'Error':
      w.string(1, m.code);
      if (m.message !== undefined) w.string(2, m.message);
      break;
    case 'Open':
      w.string(1, m.target);
      if (m.cols !== undefined) w.uint(2, m.cols);
      if (m.rows !== undefined) w.uint(3, m.rows);
      if (m.theme !== undefined) w.uints(4, m.theme);
      if (m.cell_px !== undefined) w.uints(5, m.cell_px);
      if (m.egress !== undefined) w.string(6, m.egress);
      if (m.size !== undefined) w.uints(7, m.size);
      if (m.keyboard !== undefined) w.string(8, m.keyboard);
      if (m.audio !== undefined) w.string(9, m.audio);
      if (m.scale !== undefined) w.uint(10, m.scale);
      if (m.pack !== undefined) w.string(11, m.pack);
      if (m.video !== undefined) w.strings(12, m.video);
      break;
    case 'Opened':
      w.string(1, m.session_id).uint(2, m.channel).string(3, m.viewer_id);
      break;
    case 'Join':
      w.string(1, m.session_id);
      if (m.egress !== undefined) w.string(2, m.egress);
      if (m.audio !== undefined) w.string(3, m.audio);
      if (m.pack !== undefined) w.string(4, m.pack);
      if (m.video !== undefined) w.strings(5, m.video);
      break;
    case 'Joined':
      w.string(1, m.session_id).uint(2, m.channel).string(3, m.viewer_id).string(4, m.role);
      if (m.recording !== undefined) w.string(5, m.recording);
      break;
    case 'Resume':
      w.string(1, m.session_id).string(2, m.viewer_id).uint(3, m.last_seq);
      if (m.egress !== undefined) w.string(4, m.egress);
      if (m.display_seq !== undefined) w.uint(5, m.display_seq);
      if (m.audio !== undefined) w.string(6, m.audio);
      if (m.pack !== undefined) w.string(7, m.pack);
      if (m.video !== undefined) w.strings(8, m.video);
      break;
    case 'Resumed':
      w.string(1, m.session_id).uint(2, m.channel).string(3, m.role);
      if (m.display_seq !== undefined) w.uint(4, m.display_seq);
      break;
    case 'Close':
      break;
    case 'Closed':
      w.string(1, m.reason);
      if (m.exit_status !== undefined) w.uint(2, m.exit_status);
      if (m.exit_signal !== undefined) w.string(3, m.exit_signal);
      break;
    case 'Challenge':
      w.bytes(1, m.nonce);
      break;
    case 'Proof':
      w.bytes(1, m.signature);
      break;
    case 'AuthPrompt':
      w.uint(1, m.round).strings(2, m.prompts).uints(3, m.echo);
      if (m.name !== undefined) w.string(4, m.name);
      if (m.instruction !== undefined) w.string(5, m.instruction);
      break;
    case 'AuthAnswer':
      w.uint(1, m.round).strings(2, m.answers);
      break;
    case 'Lease':
      w.string(1, m.state).string(2, m.role);
      if (m.request !== undefined) w.string(3, m.request);
      if (m.reason !== undefined) w.string(4, m.reason);
      break;
    case 'Watchers':
      w.uint(1, m.count).uints(2, m.numbers).strings(3, m.names).strings(4, m.roles).uint(5, m.you);
      break;
    case 'Marks':
      w.uints(1, m.screen).uints(2, m.ids).strings(3, m.kinds).uints(4, m.rects).strings(5, m.labels).strings(6, m.texts);
      break;
    default:
      writeFilesMessage(w, m);
  }
  return w.finish();
}

function leaseState(raw: Uint8Array): LeaseState {
  const s = string(raw);
  const state = LEASE_STATES.find((v) => v === s);
  if (state === undefined) throw new DecodeError('invalid_value');
  return state;
}

function requestKind(raw: Uint8Array): RequestKind {
  const s = string(raw);
  const kind = REQUEST_KINDS.find((v) => v === s);
  if (kind === undefined) throw new DecodeError('invalid_value');
  return kind;
}

function requestReason(raw: Uint8Array): string {
  if (raw.length < 1 || raw.length > MAX_REQUEST_REASON_BYTES) throw new DecodeError('invalid_value');
  return string(raw);
}

function nonEmptyUints(raw: Uint8Array): number[] {
  const v = uints(raw);
  if (v.length === 0) throw new DecodeError('invalid_value');
  return v;
}

/** `Watchers.numbers`: 1–64 of them, each at least 1, strictly increasing. */
function watcherNumbers(raw: Uint8Array): number[] {
  const v = uints(raw);
  const increasing = v.every((n, i) => i === 0 || n > v[i - 1]!);
  if (v.length < 1 || v.length > MAX_WATCHERS_LISTED || v[0]! < 1 || !increasing) {
    throw new DecodeError('invalid_value');
  }
  return v;
}

/** `Watchers.names`: at most 64, each 1–256 bytes. */
function watcherNames(raw: Uint8Array): string[] {
  const v = strings(raw);
  if (v.length > MAX_WATCHERS_LISTED || v.some((n) => n.length === 0 || utf8Length(n) > MAX_WATCHER_NAME_BYTES)) {
    throw new DecodeError('invalid_value');
  }
  return v;
}

/** `Watchers.roles`: at most 64, each a role. */
function watcherRoles(raw: Uint8Array): Role[] {
  const v = strings(raw);
  if (v.length > MAX_WATCHERS_LISTED) throw new DecodeError('invalid_value');
  return v.map((s) => {
    const r = ROLES.find((x) => x === s);
    if (r === undefined) throw new DecodeError('invalid_value');
    return r;
  });
}

function markKinds(raw: Uint8Array): MarkKind[] {
  return strings(raw).map((s) => {
    const k = MARK_KINDS.find((x) => x === s);
    if (k === undefined) throw new DecodeError('invalid_value');
    return k;
  });
}

/** `Marks`' rules: lists as long as `ids` (at most 16, increasing from 1), a screen of 1–8192 a
 * side, each rect within it (a box's and a circle's sized, a point's and a note's not), a label of
 * at most 256 bytes, and text on a note alone (1–1120 bytes). */
function validMarks(m: Marks): boolean {
  const n = m.ids.length;
  const [w = 0, h = 0] = m.screen;
  const side = (v: number) => v >= 1 && v <= 8192;
  return (
    m.screen.length === 2 && side(w) && side(h) && n <= MAX_MARKS &&
    m.ids.every((id, i) => id > (i === 0 ? 0 : m.ids[i - 1]!)) &&
    m.kinds.length === n && m.rects.length === 4 * n && m.labels.length === n && m.texts.length === n &&
    m.kinds.every((k, i) => {
      const [x, y, rw, rh] = m.rects.slice(4 * i, 4 * i + 4) as [number, number, number, number];
      const sized = k === 'box' || k === 'circle';
      const text = utf8Length(m.texts[i]!);
      return (
        x < w && y < h && x + rw <= w && y + rh <= h &&
        (sized ? rw >= 1 && rh >= 1 : rw === 0 && rh === 0) &&
        (k === 'note' ? text >= 1 && text <= 1120 : text === 0) &&
        utf8Length(m.labels[i]!) <= 256
      );
    })
  );
}

function clientMode(raw: Uint8Array): ClientMode {
  const s = string(raw);
  const mode = CLIENT_MODES.find((m) => m === s);
  if (mode === undefined) throw new DecodeError('invalid_value');
  return mode;
}

function terminalSize(raw: Uint8Array): number {
  const n = uint(raw);
  if (n < 1 || n > MAX_TERMINAL_SIZE) throw new DecodeError('invalid_value');
  return n;
}

function role(raw: Uint8Array): Role {
  const s = string(raw);
  const r = ROLES.find((x) => x === s);
  if (r === undefined) throw new DecodeError('invalid_value');
  return r;
}

function keyboardValue(raw: Uint8Array): KeyboardLayoutId {
  const s = string(raw);
  const id = KEYBOARD_LAYOUTS.find((x) => x === s);
  if (id === undefined) throw new DecodeError('invalid_value');
  return id;
}

function videoValue(raw: Uint8Array): VideoCodec[] {
  const names = strings(raw);
  if (!validVideoCodecs(names)) throw new DecodeError('invalid_value');
  return names;
}

function packValue(raw: Uint8Array): Pack {
  const s = string(raw);
  const pack = PACKS.find((x) => x === s);
  if (pack === undefined) throw new DecodeError('invalid_value');
  return pack;
}

function audioValue(raw: Uint8Array): AudioCodec {
  const s = string(raw);
  const codec = AUDIO_CODECS.find((x) => x === s);
  if (codec === undefined) throw new DecodeError('invalid_value');
  return codec;
}

function egressValue(raw: Uint8Array): Egress {
  const s = string(raw);
  const e = EGRESSES.find((x) => x === s);
  if (e === undefined) throw new DecodeError('invalid_value');
  return e;
}

function desktopSize(raw: Uint8Array): [number, number] {
  const v = uints(raw);
  const side = (n: number): boolean => n >= MIN_DESKTOP_SIDE && n <= MAX_DESKTOP_SIDE;
  if (v.length !== 2 || !side(v[0]!) || v[0]! % 2 !== 0 || !side(v[1]!)) throw new DecodeError('invalid_value');
  return [v[0]!, v[1]!];
}

/** `Open.scale` and `Resize.scale`: a *uint*, `MIN_DESKTOP_SCALE`–`MAX_DESKTOP_SCALE`. */
export const desktopScale = ranged(MIN_DESKTOP_SCALE, MAX_DESKTOP_SCALE);

function closeReason(raw: Uint8Array): CloseReason {
  const s = string(raw);
  const reason = CLOSE_REASONS.find((r) => r === s);
  if (reason === undefined) throw new DecodeError('invalid_value');
  return reason;
}

function userAgent(raw: Uint8Array): string {
  const s = string(raw);
  if (utf8Length(s) > MAX_USER_AGENT) throw new DecodeError('invalid_value');
  return s;
}

function ticket(raw: Uint8Array): string {
  const s = string(raw);
  if (utf8Length(s) > MAX_TICKET) throw new DecodeError('invalid_value');
  return s;
}

/** AuthPrompt.round and AuthAnswer.round: at least 1. */
function authRound(raw: Uint8Array): number {
  const n = uint(raw);
  if (n < 1) throw new DecodeError('invalid_value');
  return n;
}

/** Prompts or answers: 1–MAX_AUTH_PROMPTS strings, each at most `max` bytes. */
function authStrings(max: number): (raw: Uint8Array) => string[] {
  return (raw) => {
    const values = strings(raw);
    if (values.length < 1 || values.length > MAX_AUTH_PROMPTS || values.some((v) => utf8Length(v) > max)) {
      throw new DecodeError('invalid_value');
    }
    return values;
  };
}

/** AuthPrompt.echo: each 0 or 1. */
function echoFlags(raw: Uint8Array): number[] {
  const values = uints(raw);
  if (values.some((v) => v > 1)) throw new DecodeError('invalid_value');
  return values;
}

/** A string of at most `max` bytes. */
function boundedString(max: number): (raw: Uint8Array) => string {
  return (raw) => {
    const s = string(raw);
    if (utf8Length(s) > max) throw new DecodeError('invalid_value');
    return s;
  };
}

/** *bytes* of exactly `n`. */
function fixedBytes(n: number): (raw: Uint8Array) => Uint8Array {
  return (raw) => {
    if (raw.length !== n) throw new DecodeError('invalid_value');
    return bytes(raw);
  };
}

export function decodeControl(payload: Uint8Array): ControlMessage {
  const [msgType, fields] = readMessage(payload);
  switch (msgType) {
    case MsgType.Hello: {
      const f = collect(fields, { 1: nonEmptyUints, 2: clientMode, 3: userAgent, 4: ticket, 5: bool, 6: bool, 7: bool, 8: bool, 9: bool });
      const hello: Hello = {
        type: 'Hello',
        versions: required(f.get(1) as number[] | undefined),
        client_mode: required(f.get(2) as ClientMode | undefined),
      };
      const ua = f.get(3) as string | undefined;
      if (ua !== undefined) hello.user_agent = ua;
      const t = f.get(4) as string | undefined;
      if (t !== undefined) hello.ticket = t;
      if (f.get(5) === true) hello.video_received = true;
      if (f.get(6) === true) hello.exact = true;
      if (f.get(7) === true) hello.screen = true;
      if (f.get(8) === true) hello.packed_many = true;
      if (f.get(9) === true) hello.exact_zstd = true;
      return hello;
    }
    case MsgType.Welcome: {
      const f = collect(fields, { 1: uint, 2: string, 3: string, 4: uint });
      return {
        type: 'Welcome',
        version: required(f.get(1) as number | undefined),
        connection_id: required(f.get(2) as string | undefined),
        server_version: required(f.get(3) as string | undefined),
        heartbeat_ms: required(f.get(4) as number | undefined),
      };
    }
    case MsgType.Ping:
    case MsgType.Pong: {
      const f = collect(fields, { 1: uint });
      const nonce = required(f.get(1) as number | undefined);
      return msgType === MsgType.Ping ? { type: 'Ping', nonce } : { type: 'Pong', nonce };
    }
    case MsgType.Error: {
      const f = collect(fields, { 1: string, 2: string });
      const error: ErrorMessage = { type: 'Error', code: required(f.get(1) as string | undefined) };
      const message = f.get(2) as string | undefined;
      if (message !== undefined) error.message = message;
      return error;
    }
    case MsgType.Open: {
      const f = collect(fields, {
        1: string,
        2: terminalSize,
        3: terminalSize,
        4: themeValue,
        5: cellPxValue,
        6: egressValue,
        7: desktopSize,
        8: keyboardValue,
        9: audioValue,
        10: desktopScale,
        11: packValue,
        12: videoValue,
      });
      const open: Open = { type: 'Open', target: required(f.get(1) as string | undefined) };
      const cols = f.get(2) as number | undefined;
      if (cols !== undefined) open.cols = cols;
      const rows = f.get(3) as number | undefined;
      if (rows !== undefined) open.rows = rows;
      const theme = f.get(4) as number[] | undefined;
      if (theme !== undefined) open.theme = theme;
      const cellPx = f.get(5) as [number, number] | undefined;
      if (cellPx !== undefined) open.cell_px = cellPx;
      const egress = f.get(6) as Egress | undefined;
      if (egress !== undefined) open.egress = egress;
      const size = f.get(7) as [number, number] | undefined;
      if (size !== undefined) open.size = size;
      const keyboard = f.get(8) as KeyboardLayoutId | undefined;
      if (keyboard !== undefined) open.keyboard = keyboard;
      const audio = f.get(9) as AudioCodec | undefined;
      if (audio !== undefined) open.audio = audio;
      const scale = f.get(10) as number | undefined;
      if (scale !== undefined) open.scale = scale;
      const pack = f.get(11) as Pack | undefined;
      if (pack !== undefined) open.pack = pack;
      const video = f.get(12) as VideoCodec[] | undefined;
      if (video !== undefined) open.video = video;
      return open;
    }
    case MsgType.Opened: {
      const f = collect(fields, { 1: string, 2: uint, 3: string });
      return {
        type: 'Opened',
        session_id: required(f.get(1) as string | undefined),
        channel: required(f.get(2) as number | undefined),
        viewer_id: required(f.get(3) as string | undefined),
      };
    }
    case MsgType.Join: {
      const f = collect(fields, { 1: string, 2: egressValue, 3: audioValue, 4: packValue, 5: videoValue });
      const join: Join = { type: 'Join', session_id: required(f.get(1) as string | undefined) };
      const egress = f.get(2) as Egress | undefined;
      if (egress !== undefined) join.egress = egress;
      const audio = f.get(3) as AudioCodec | undefined;
      if (audio !== undefined) join.audio = audio;
      const pack = f.get(4) as Pack | undefined;
      if (pack !== undefined) join.pack = pack;
      const video = f.get(5) as VideoCodec[] | undefined;
      if (video !== undefined) join.video = video;
      return join;
    }
    case MsgType.Joined: {
      const f = collect(fields, { 1: string, 2: uint, 3: string, 4: role, 5: string });
      const joined: Joined = {
        type: 'Joined',
        session_id: required(f.get(1) as string | undefined),
        channel: required(f.get(2) as number | undefined),
        viewer_id: required(f.get(3) as string | undefined),
        role: required(f.get(4) as Role | undefined),
      };
      const recording = f.get(5) as string | undefined;
      if (recording !== undefined) joined.recording = recording;
      return joined;
    }
    case MsgType.Resume: {
      const f = collect(fields, {
        1: string,
        2: string,
        3: uint,
        4: egressValue,
        5: positive,
        6: audioValue,
        7: packValue,
        8: videoValue,
      });
      const resume: Resume = {
        type: 'Resume',
        session_id: required(f.get(1) as string | undefined),
        viewer_id: required(f.get(2) as string | undefined),
        last_seq: required(f.get(3) as number | undefined),
      };
      const egress = f.get(4) as Egress | undefined;
      if (egress !== undefined) resume.egress = egress;
      const displaySeq = f.get(5) as number | undefined;
      if (displaySeq !== undefined) resume.display_seq = displaySeq;
      const audio = f.get(6) as AudioCodec | undefined;
      if (audio !== undefined) resume.audio = audio;
      const pack = f.get(7) as Pack | undefined;
      if (pack !== undefined) resume.pack = pack;
      const video = f.get(8) as VideoCodec[] | undefined;
      if (video !== undefined) resume.video = video;
      return resume;
    }
    case MsgType.Resumed: {
      const f = collect(fields, { 1: string, 2: uint, 3: role, 4: positive });
      const resumed: Resumed = {
        type: 'Resumed',
        session_id: required(f.get(1) as string | undefined),
        channel: required(f.get(2) as number | undefined),
        role: required(f.get(3) as Role | undefined),
      };
      const displaySeq = f.get(4) as number | undefined;
      if (displaySeq !== undefined) resumed.display_seq = displaySeq;
      return resumed;
    }
    case MsgType.Close:
      collect(fields, {});
      return { type: 'Close' };
    case MsgType.Closed: {
      const f = collect(fields, { 1: closeReason, 2: uint, 3: string });
      const closed: Closed = { type: 'Closed', reason: required(f.get(1) as CloseReason | undefined) };
      const status = f.get(2) as number | undefined;
      if (status !== undefined) closed.exit_status = status;
      const signal = f.get(3) as string | undefined;
      if (signal !== undefined) closed.exit_signal = signal;
      return closed;
    }
    case MsgType.Challenge: {
      const f = collect(fields, { 1: fixedBytes(NONCE_LEN) });
      return { type: 'Challenge', nonce: required(f.get(1) as Uint8Array | undefined) };
    }
    case MsgType.Proof: {
      const f = collect(fields, { 1: fixedBytes(SIGNATURE_LEN) });
      return { type: 'Proof', signature: required(f.get(1) as Uint8Array | undefined) };
    }
    case MsgType.AuthPrompt: {
      const f = collect(fields, {
        1: authRound,
        2: authStrings(MAX_PROMPT_BYTES),
        3: echoFlags,
        4: boundedString(MAX_AUTH_NAME_BYTES),
        5: boundedString(MAX_AUTH_INSTRUCTION_BYTES),
      });
      const prompt: AuthPrompt = {
        type: 'AuthPrompt',
        round: required(f.get(1) as number | undefined),
        prompts: required(f.get(2) as string[] | undefined),
        echo: required(f.get(3) as number[] | undefined),
      };
      // The cross-field rule, after missing_field.
      if (prompt.echo.length !== prompt.prompts.length) throw new DecodeError('invalid_value');
      const name = f.get(4) as string | undefined;
      if (name !== undefined) prompt.name = name;
      const instruction = f.get(5) as string | undefined;
      if (instruction !== undefined) prompt.instruction = instruction;
      return prompt;
    }
    case MsgType.AuthAnswer: {
      const f = collect(fields, { 1: authRound, 2: authStrings(MAX_ANSWER_BYTES) });
      return {
        type: 'AuthAnswer',
        round: required(f.get(1) as number | undefined),
        answers: required(f.get(2) as string[] | undefined),
      };
    }
    case MsgType.Lease: {
      const f = collect(fields, { 1: leaseState, 2: role, 3: requestKind, 4: requestReason });
      const m: Lease = {
        type: 'Lease',
        state: required(f.get(1) as LeaseState | undefined),
        role: required(f.get(2) as Role | undefined),
      };
      const request = f.get(3) as RequestKind | undefined;
      const reason = f.get(4) as string | undefined;
      // The pair rule, after missing_field: a request and its reason come together.
      if ((request === undefined) !== (reason === undefined)) throw new DecodeError('invalid_value');
      if (request !== undefined) m.request = request;
      if (reason !== undefined) m.reason = reason;
      return m;
    }
    case MsgType.Watchers: {
      const f = collect(fields, { 1: positive, 2: watcherNumbers, 3: watcherNames, 4: watcherRoles, 5: positive });
      const m: Watchers = {
        type: 'Watchers',
        count: required(f.get(1) as number | undefined),
        numbers: required(f.get(2) as number[] | undefined),
        names: required(f.get(3) as string[] | undefined),
        roles: required(f.get(4) as Role[] | undefined),
        you: required(f.get(5) as number | undefined),
      };
      // The cross-field rules, after missing_field.
      const n = m.numbers.length;
      if (n > m.count || m.names.length !== n || m.roles.length !== n || !m.numbers.includes(m.you)) {
        throw new DecodeError('invalid_value');
      }
      return m;
    }
    case MsgType.Marks: {
      const f = collect(fields, { 1: uints, 2: uints, 3: markKinds, 4: uints, 5: strings, 6: strings });
      const m: Marks = {
        type: 'Marks',
        screen: required(f.get(1) as number[] | undefined),
        ids: required(f.get(2) as number[] | undefined),
        kinds: required(f.get(3) as MarkKind[] | undefined),
        rects: required(f.get(4) as number[] | undefined),
        labels: required(f.get(5) as string[] | undefined),
        texts: required(f.get(6) as string[] | undefined),
      };
      // The rules, after missing_field: as the Rust codec's `Marks::valid`.
      if (!validMarks(m)) throw new DecodeError('invalid_value');
      return m;
    }
    default: {
      const m = readFilesMessage(msgType, fields);
      if (m === null) throw new DecodeError('unknown_message_type');
      return m;
    }
  }
}
