// Input-channel messages (channel 1): a desktop session's pointer and keys, from the
// client, and the server's notices.

import { DecodeError } from './errors.ts';
import { MessageWriter, bool, collect, inRange, positive, ranged, readMessage, required, sint, uint } from './message.ts';
import { MAX_DESKTOP_SIDE, MIN_DESKTOP_SIDE, desktopScale } from './control.ts';
import { type Notice, readNotice, writeNotice } from './terminal.ts';

export const InputMsgType = { Pointer: 1, KeySym: 2, Notice: 3, Scancode: 4, Sync: 5, Resize: 6 } as const;

/** The largest pointer coordinate. */
export const MAX_POINTER_COORD = 8191;
/** `Pointer.buttons` bits: the buttons held. */
export const PointerButtons = { left: 1, middle: 2, right: 4 } as const;
/** `Pointer.wheel`: one notch. */
export const Wheel = { up: 1, down: 2, left: 3, right: 4 } as const;
/** The largest X keysym: 29 bits. */
export const MAX_KEYSYM = 0x1fffffff;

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

/** A `Pointer.dx` or `dy`: a sint within ±`MAX_POINTER_COORD`. */
function motion(raw: Uint8Array): number {
  return inRange(sint(raw), -MAX_POINTER_COORD, MAX_POINTER_COORD);
}

/** A field that must be a set-1 scancode. */
function scancode(raw: Uint8Array): number {
  const n = uint(raw);
  if (!isScancode(n)) throw new DecodeError('invalid_value');
  return n;
}

/** Whether `code` is a `Scancode.code`. */
export function isScancode(code: number): boolean {
  return (code >= 0x01 && code <= 0x7f) || (code >= 0xe001 && code <= 0xe07f);
}

/** `Sync.locks` bits: each set when that lock is on. RDP's `TS_SYNC_EVENT` flags. */
export const Locks = { scrollLock: 1, numLock: 2, capsLock: 4, kanaLock: 8 } as const;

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

export function encodeInput(m: InputMessage): Uint8Array {
  const w = new MessageWriter(InputMsgType[m.type]);
  switch (m.type) {
    case 'Pointer':
      w.uint(1, m.x).uint(2, m.y).uint(3, m.buttons);
      if (m.wheel !== undefined) w.uint(4, m.wheel);
      if (m.seq !== undefined) w.uint(5, m.seq);
      if (m.dx !== undefined && m.dy !== undefined) w.sint(6, m.dx).sint(7, m.dy);
      break;
    case 'KeySym':
      w.uint(1, m.keysym).bool(2, m.down);
      if (m.code !== undefined) w.uint(3, m.code);
      break;
    case 'Scancode':
      w.uint(1, m.code).bool(2, m.down);
      break;
    case 'Notice':
      writeNotice(w, m);
      break;
    case 'Sync':
      w.uint(1, m.locks);
      break;
    case 'Resize':
      w.uint(1, m.width).uint(2, m.height).uint(3, m.scale);
      break;
  }
  return w.finish();
}

export function decodeInput(payload: Uint8Array): InputMessage {
  const [msgType, fields] = readMessage(payload);
  switch (msgType) {
    case InputMsgType.Pointer: {
      const coord = ranged(0, MAX_POINTER_COORD);
      const f = collect(fields, {
        1: coord,
        2: coord,
        3: ranged(0, 7),
        4: ranged(Wheel.up, Wheel.right),
        5: positive,
        6: motion,
        7: motion,
      });
      const pointer: Pointer = {
        type: 'Pointer',
        x: required(f.get(1) as number | undefined),
        y: required(f.get(2) as number | undefined),
        buttons: required(f.get(3) as number | undefined),
      };
      const wheel = f.get(4) as number | undefined;
      if (wheel !== undefined) pointer.wheel = wheel;
      const seq = f.get(5) as number | undefined;
      if (seq !== undefined) pointer.seq = seq;
      // The cross-field rule, after missing_field: dx and dy come together.
      const dx = f.get(6) as number | undefined;
      const dy = f.get(7) as number | undefined;
      if ((dx === undefined) !== (dy === undefined)) throw new DecodeError('invalid_value');
      if (dx !== undefined && dy !== undefined) {
        pointer.dx = dx;
        pointer.dy = dy;
      }
      return pointer;
    }
    case InputMsgType.KeySym: {
      const f = collect(fields, { 1: ranged(1, MAX_KEYSYM), 2: bool, 3: scancode });
      const key: KeySym = {
        type: 'KeySym',
        keysym: required(f.get(1) as number | undefined),
        down: required(f.get(2) as boolean | undefined),
      };
      const code = f.get(3) as number | undefined;
      if (code !== undefined) key.code = code;
      return key;
    }
    case InputMsgType.Scancode: {
      const f = collect(fields, { 1: scancode, 2: bool });
      return {
        type: 'Scancode',
        code: required(f.get(1) as number | undefined),
        down: required(f.get(2) as boolean | undefined),
      };
    }
    case InputMsgType.Notice:
      return readNotice(fields);
    case InputMsgType.Sync: {
      const f = collect(fields, { 1: ranged(0, 15) });
      return { type: 'Sync', locks: required(f.get(1) as number | undefined) };
    }
    case InputMsgType.Resize: {
      const side = ranged(MIN_DESKTOP_SIDE, MAX_DESKTOP_SIDE);
      const width = (raw: Uint8Array): number => {
        const n = side(raw);
        if (n % 2 !== 0) throw new DecodeError('invalid_value');
        return n;
      };
      const f = collect(fields, { 1: width, 2: side, 3: desktopScale });
      return {
        type: 'Resize',
        width: required(f.get(1) as number | undefined),
        height: required(f.get(2) as number | undefined),
        scale: required(f.get(3) as number | undefined),
      };
    }
    default:
      throw new DecodeError('unknown_message_type');
  }
}
