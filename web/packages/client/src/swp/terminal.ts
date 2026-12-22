// Terminal-channel (channel 3) messages. The server runs the authoritative terminal
// and sends each viewer `Diff`s in a restricted VT subset; clients send `Key`, `Paste`, `Resize`
// and `Ack`. `Input` and `Output` are retired but still decode. There are also the
// client's `Appearance`, `Mouse` and `Focus`, and the server's `Modes`, `Notice` and `Clipboard`;
// `Key.seq` and `Paste.seq`, which number the controller page's input, and
// `Diff.colors` and `Diff.echo_ack` (crates/salsa-proto/README.md §6a).

import { DecodeError } from './errors.ts';
import { MessageWriter, bool, bytes, collect, readMessage, required, string, uint, uints } from './message.ts';

export const TerminalMsgType = {
  Input: 1,
  Resize: 2,
  Output: 3,
  Diff: 4,
  Ack: 5,
  Key: 6,
  Paste: 7,
  Appearance: 8,
  Mouse: 9,
  Focus: 10,
  Modes: 11,
  Notice: 12,
  Clipboard: 13,
} as const;

/** The most bytes one `Input` carries. */
export const MAX_INPUT = 64 * 1024;
/** The longest `Paste.text`, in UTF-8 bytes. */
export const MAX_PASTE = 1024 * 1024;

/** The longest `Clipboard.text`, in UTF-8 bytes. */
export const MAX_CLIPBOARD = 1024 * 1024;
/** The longest `Notice.kind` and `Notice.detail`, in UTF-8 bytes. */
export const MAX_NOTICE_FIELD = 64;
/** The number of colours in a theme: foreground, background, cursor, then palette 0–15. */
export const THEME_LEN = 19;
/** The largest `cell_px` dimension, in device pixels; both are at least 1. */
export const MAX_CELL_PX = 1024;
/** The most `Modes.mouse` can be. */
export const MAX_MOUSE_LEVEL = 4;

/** `Key.mods` bits. */
export const Mods = { shift: 1, alt: 2, ctrl: 4, meta: 8 } as const;

/** `Key.action`: 0 press, 1 repeat, 2 release. */
export const KeyAction = { press: 0, repeat: 1, release: 2 } as const;

/** `Mouse.action`. */
export const MouseAction = { press: 0, release: 1, motion: 2 } as const;

/** `Mouse.button`. */
export const MouseButton = {
  none: 0,
  left: 1,
  middle: 2,
  right: 3,
  wheelUp: 4,
  wheelDown: 5,
  wheelLeft: 6,
  wheelRight: 7,
  back: 8,
  forward: 9,
} as const;

export const NOTICE_ACTIONS = ['blocked', 'allowed'] as const;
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

export type TerminalMessage =
  | Input
  | Resize
  | Output
  | Diff
  | Ack
  | Key
  | Paste
  | Appearance
  | Mouse
  | Focus
  | Modes
  | Notice
  | Clipboard;

export function encodeTerminal(m: TerminalMessage): Uint8Array {
  const w = new MessageWriter(TerminalMsgType[m.type]);
  switch (m.type) {
    case 'Input':
    case 'Output':
      w.bytes(1, m.data);
      break;
    case 'Resize':
      w.uint(1, m.cols).uint(2, m.rows);
      break;
    case 'Diff':
      w.uint(1, m.seq).uint(2, m.epoch).uint(3, m.cols).uint(4, m.rows).bytes(5, m.data).bool(6, m.full);
      if (m.gap !== undefined) w.uints(7, m.gap);
      if (m.colors !== undefined) w.uints(8, m.colors);
      if (m.echo_ack !== undefined) w.uint(9, m.echo_ack);
      break;
    case 'Ack':
      w.uint(1, m.seq);
      break;
    case 'Key':
      w.string(1, m.key).string(2, m.code).uint(3, m.mods);
      if (m.text !== undefined) w.string(4, m.text);
      w.uint(5, m.action);
      if (m.seq !== undefined) w.uint(6, m.seq);
      break;
    case 'Paste':
      w.string(1, m.text);
      if (m.seq !== undefined) w.uint(2, m.seq);
      break;
    case 'Clipboard':
      w.string(1, m.text);
      break;
    case 'Appearance':
      w.uints(1, m.theme).uints(2, m.cell_px);
      break;
    case 'Mouse':
      w.uint(1, m.action).uint(2, m.button).uint(3, m.mods).uint(4, m.x).uint(5, m.y);
      break;
    case 'Focus':
      w.bool(1, m.focused);
      break;
    case 'Modes':
      w.uint(1, m.mouse).bool(2, m.focus).bool(3, m.alt_scroll);
      if (m.releases) w.bool(4, true);
      break;
    case 'Notice':
      writeNotice(w, m);
      break;
  }
  return w.finish();
}

/** Exactly `THEME_LEN` colours, each at most 0xFFFFFF. */
export function themeValue(raw: Uint8Array): number[] {
  const v = uints(raw);
  if (v.length !== THEME_LEN || v.some((c) => c > 0xffffff)) throw new DecodeError('invalid_value');
  return v;
}

/** Exactly 2 values, each 1–`MAX_CELL_PX`. */
export function cellPxValue(raw: Uint8Array): [number, number] {
  const v = uints(raw);
  if (v.length !== 2 || v.some((n) => n < 1 || n > MAX_CELL_PX)) throw new DecodeError('invalid_value');
  return [v[0]!, v[1]!];
}

function gapValue(raw: Uint8Array): [number, number] {
  const v = uints(raw);
  if (v.length !== 2 || v[1]! < 1) throw new DecodeError('invalid_value');
  return [v[0]!, v[1]!];
}

/** `Diff.colors`: exactly 3 colours, each at most 0xFFFFFF. */
function colorsValue(raw: Uint8Array): [number, number, number] {
  const v = uints(raw);
  if (v.length !== 3 || v.some((c) => c > 0xffffff)) throw new DecodeError('invalid_value');
  return [v[0]!, v[1]!, v[2]!];
}

/** A uint of at least 1: `Key.seq`, `Paste.seq`, `Diff.echo_ack` and `Notice.count`. */
function positive(raw: Uint8Array): number {
  const n = uint(raw);
  if (n < 1) throw new DecodeError('invalid_value');
  return n;
}

function range(max: number): (raw: Uint8Array) => number {
  return (raw) => {
    const n = uint(raw);
    if (n > max) throw new DecodeError('invalid_value');
    return n;
  };
}

function noticeField(raw: Uint8Array): string {
  if (raw.length > MAX_NOTICE_FIELD) throw new DecodeError('invalid_value');
  return string(raw);
}

function noticeAction(raw: Uint8Array): NoticeAction {
  const s = string(raw);
  const action = NOTICE_ACTIONS.find((a) => a === s);
  if (action === undefined) throw new DecodeError('invalid_value');
  return action;
}

/** A `Notice`'s fields; the input channel's `Notice` shares them. */
export function writeNotice(w: MessageWriter, m: Omit<Notice, 'type'>): void {
  w.string(1, m.kind).string(2, m.action).uint(3, m.count);
  if (m.detail !== undefined) w.string(4, m.detail);
}

export function readNotice(fields: Iterable<[number, Uint8Array]>): Notice {
  const f = collect(fields, { 1: noticeField, 2: noticeAction, 3: positive, 4: noticeField });
  const notice: Notice = {
    type: 'Notice',
    kind: required(f.get(1) as string | undefined),
    action: required(f.get(2) as NoticeAction | undefined),
    count: required(f.get(3) as number | undefined),
  };
  const detail = f.get(4) as string | undefined;
  if (detail !== undefined) notice.detail = detail;
  return notice;
}

function clipboardText(raw: Uint8Array): string {
  if (raw.length > MAX_CLIPBOARD) throw new DecodeError('invalid_value');
  return string(raw);
}

function input(raw: Uint8Array): Uint8Array {
  if (raw.length > MAX_INPUT) throw new DecodeError('invalid_value');
  return bytes(raw);
}

function pasteText(raw: Uint8Array): string {
  if (raw.length > MAX_PASTE) throw new DecodeError('invalid_value');
  return string(raw);
}

export function decodeTerminal(payload: Uint8Array): TerminalMessage {
  const [msgType, fields] = readMessage(payload);
  switch (msgType) {
    case TerminalMsgType.Input: {
      const f = collect(fields, { 1: input });
      return { type: 'Input', data: required(f.get(1) as Uint8Array | undefined) };
    }
    case TerminalMsgType.Output: {
      const f = collect(fields, { 1: bytes });
      return { type: 'Output', data: required(f.get(1) as Uint8Array | undefined) };
    }
    case TerminalMsgType.Resize: {
      const f = collect(fields, { 1: uint, 2: uint });
      return {
        type: 'Resize',
        cols: required(f.get(1) as number | undefined),
        rows: required(f.get(2) as number | undefined),
      };
    }
    case TerminalMsgType.Diff: {
      const f = collect(fields, { 1: uint, 2: uint, 3: uint, 4: uint, 5: bytes, 6: bool, 7: gapValue, 8: colorsValue, 9: positive });
      const diff: Diff = {
        type: 'Diff',
        seq: required(f.get(1) as number | undefined),
        epoch: required(f.get(2) as number | undefined),
        cols: required(f.get(3) as number | undefined),
        rows: required(f.get(4) as number | undefined),
        data: required(f.get(5) as Uint8Array | undefined),
        full: required(f.get(6) as boolean | undefined),
      };
      const gap = f.get(7) as [number, number] | undefined;
      if (gap !== undefined) diff.gap = gap;
      const colors = f.get(8) as [number, number, number] | undefined;
      if (colors !== undefined) diff.colors = colors;
      const echoAck = f.get(9) as number | undefined;
      if (echoAck !== undefined) diff.echo_ack = echoAck;
      return diff;
    }
    case TerminalMsgType.Ack: {
      const f = collect(fields, { 1: uint });
      return { type: 'Ack', seq: required(f.get(1) as number | undefined) };
    }
    case TerminalMsgType.Key: {
      const f = collect(fields, { 1: string, 2: string, 3: uint, 4: string, 5: range(KeyAction.release), 6: positive });
      const key: Key = {
        type: 'Key',
        key: required(f.get(1) as string | undefined),
        code: required(f.get(2) as string | undefined),
        mods: required(f.get(3) as number | undefined),
        action: 0,
      };
      const text = f.get(4) as string | undefined;
      if (text !== undefined) key.text = text;
      key.action = required(f.get(5) as number | undefined);
      const seq = f.get(6) as number | undefined;
      if (seq !== undefined) key.seq = seq;
      return key;
    }
    case TerminalMsgType.Paste: {
      const f = collect(fields, { 1: pasteText, 2: positive });
      const paste: Paste = { type: 'Paste', text: required(f.get(1) as string | undefined) };
      const seq = f.get(2) as number | undefined;
      if (seq !== undefined) paste.seq = seq;
      return paste;
    }
    case TerminalMsgType.Appearance: {
      const f = collect(fields, { 1: themeValue, 2: cellPxValue });
      return {
        type: 'Appearance',
        theme: required(f.get(1) as number[] | undefined),
        cell_px: required(f.get(2) as [number, number] | undefined),
      };
    }
    case TerminalMsgType.Mouse: {
      const f = collect(fields, { 1: range(MouseAction.motion), 2: range(MouseButton.forward), 3: uint, 4: uint, 5: uint });
      return {
        type: 'Mouse',
        action: required(f.get(1) as number | undefined),
        button: required(f.get(2) as number | undefined),
        mods: required(f.get(3) as number | undefined),
        x: required(f.get(4) as number | undefined),
        y: required(f.get(5) as number | undefined),
      };
    }
    case TerminalMsgType.Focus: {
      const f = collect(fields, { 1: bool });
      return { type: 'Focus', focused: required(f.get(1) as boolean | undefined) };
    }
    case TerminalMsgType.Modes: {
      const f = collect(fields, { 1: range(MAX_MOUSE_LEVEL), 2: bool, 3: bool, 4: bool });
      return {
        type: 'Modes',
        mouse: required(f.get(1) as number | undefined),
        focus: required(f.get(2) as boolean | undefined),
        alt_scroll: required(f.get(3) as boolean | undefined),
        releases: (f.get(4) as boolean | undefined) ?? false,
      };
    }
    case TerminalMsgType.Notice:
      return readNotice(fields);
    case TerminalMsgType.Clipboard: {
      const f = collect(fields, { 1: clipboardText });
      return { type: 'Clipboard', text: required(f.get(1) as string | undefined) };
    }
    default:
      throw new DecodeError('unknown_message_type');
  }
}
