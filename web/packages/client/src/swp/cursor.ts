// Cursor-channel messages (channel 4): the pointer's shape, which the client draws
// itself; where it is; and what a watched agent just did. Server
// → client only.

import { DecodeError } from './errors.ts';
import { MessageWriter, bytes, collect, inRange, readMessage, required, sint, string, uint, uints } from './message.ts';

export const CursorMsgType = { CursorShape: 1, CursorPosition: 2, Act: 3 } as const;

/** The largest cursor side, in pixels. */
export const MAX_CURSOR_SIDE = 256;

/** The largest CursorPosition coordinate, in desktop pixels. */
export const MAX_CURSOR_COORD = 8191;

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

export const ACT_KINDS = ['click', 'down', 'up', 'drag', 'scroll', 'key', 'key_down', 'key_up', 'type', 'type_secret', 'target'] as const;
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

/** The order of `Act`'s optional fields, from tag 2. */
const ACT_FIELDS = ['x', 'y', 'button', 'count', 'path', 'dx', 'dy', 'keys'] as const;

export function encodeCursor(m: CursorMessage): Uint8Array {
  if (m.type === 'Act') {
    const w = new MessageWriter(CursorMsgType.Act).string(1, m.kind);
    ACT_FIELDS.forEach((name, i) => {
      const v = m[name];
      if (v === undefined) return;
      if (typeof v === 'string') w.string(i + 2, v);
      else if (Array.isArray(v)) w.uints(i + 2, v);
      else if (name === 'dx' || name === 'dy') w.sint(i + 2, v);
      else w.uint(i + 2, v);
    });
    return w.finish();
  }
  if (m.type === 'CursorPosition') {
    return new MessageWriter(CursorMsgType.CursorPosition).uint(1, m.x).uint(2, m.y).finish();
  }
  return new MessageWriter(CursorMsgType[m.type])
    .uint(1, m.width)
    .uint(2, m.height)
    .uint(3, m.hot_x)
    .uint(4, m.hot_y)
    .bytes(5, m.pixels)
    .finish();
}

function cursorSide(raw: Uint8Array): number {
  const n = uint(raw);
  if (n > MAX_CURSOR_SIDE) throw new DecodeError('invalid_value');
  return n;
}

function cursorCoord(raw: Uint8Array): number {
  const n = uint(raw);
  if (n > MAX_CURSOR_COORD) throw new DecodeError('invalid_value');
  return n;
}

function decodeAct(fields: Iterable<[number, Uint8Array]>): Act {
  const scroll = (raw: Uint8Array) => inRange(sint(raw), -8191, 8191);
  const f = collect(fields, {
    1: (raw: Uint8Array) => {
      const kind = ACT_KINDS.find((k) => k === string(raw));
      if (kind === undefined) throw new DecodeError('invalid_value');
      return kind;
    },
    2: cursorCoord,
    3: cursorCoord,
    4: (raw: Uint8Array) => {
      const b = uint(raw);
      if (b !== 1 && b !== 2 && b !== 4) throw new DecodeError('invalid_value');
      return b;
    },
    5: (raw: Uint8Array) => inRange(uint(raw), 1, 4096),
    6: (raw: Uint8Array) => {
      const v = uints(raw);
      if (v.length % 2 !== 0 || v.length < 4 || v.length > 128 || v.some((c) => c > MAX_CURSOR_COORD)) throw new DecodeError('invalid_value');
      return v;
    },
    7: scroll,
    8: scroll,
    9: (raw: Uint8Array) => {
      const k = string(raw);
      inRange([...k].length, 1, 64);
      return k;
    },
  });
  const act: Act = { type: 'Act', kind: required(f.get(1) as ActKind | undefined) };
  // The cross-field rule, after missing_field: x and y come together.
  if (f.has(2) !== f.has(3)) throw new DecodeError('invalid_value');
  ACT_FIELDS.forEach((name, i) => {
    if (f.has(i + 2)) Object.assign(act, { [name]: f.get(i + 2) });
  });
  return act;
}

export function decodeCursor(payload: Uint8Array): CursorMessage {
  const [msgType, fields] = readMessage(payload);
  return msgType === CursorMsgType.Act ? decodeAct(fields) : pointerOf(msgType, fields);
}

/** `payload` as the pointer's message it is (its position or its shape), decoded as
 * `decodeCursor` decodes one and refused as it refuses one, or `null` for an `Act`: for a reader
 * of the pointer alone, which needs no act's decoder (the page's player, playback.ts). */
export function decodePointer(payload: Uint8Array): CursorPosition | CursorShape | null {
  const [msgType, fields] = readMessage(payload);
  return msgType === CursorMsgType.Act ? null : pointerOf(msgType, fields);
}

function pointerOf(msgType: number, fields: ReturnType<typeof readMessage>[1]): CursorPosition | CursorShape {
  if (msgType === CursorMsgType.CursorPosition) {
    const f = collect(fields, { 1: cursorCoord, 2: cursorCoord });
    return {
      type: 'CursorPosition',
      x: required(f.get(1) as number | undefined),
      y: required(f.get(2) as number | undefined),
    };
  }
  if (msgType !== CursorMsgType.CursorShape) throw new DecodeError('unknown_message_type');
  const f = collect(fields, { 1: cursorSide, 2: cursorSide, 3: uint, 4: uint, 5: bytes });
  const shape: CursorShape = {
    type: 'CursorShape',
    width: required(f.get(1) as number | undefined),
    height: required(f.get(2) as number | undefined),
    hot_x: required(f.get(3) as number | undefined),
    hot_y: required(f.get(4) as number | undefined),
    pixels: required(f.get(5) as Uint8Array | undefined),
  };
  // The cross-field rules, after missing_field.
  const { width, height, hot_x, hot_y, pixels } = shape;
  const valid =
    width === 0 || height === 0
      ? width === 0 && height === 0 && hot_x === 0 && hot_y === 0 && pixels.length === 0
      : hot_x < width && hot_y < height && pixels.length === width * height * 4;
  if (!valid) throw new DecodeError('invalid_value');
  return shape;
}
