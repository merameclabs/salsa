// Frames: `channel: varint | flags: u8 | len: varint | payload`, and MORE reassembly.

import { ByteWriter } from './bytes.ts';
import { DecodeError } from './errors.ts';
import { decodeVarint, encodeVarint, varintLength } from './varint.ts';

/** Flag bit 0: the message continues in the next frame on the same channel. */
export const FLAG_MORE = 0x01;
/** Flag bits 1–7 are reserved and must be 0. */
export const RESERVED_FLAGS = 0xfe;
export const MAX_FRAME_PAYLOAD = 65_536;
export const MAX_MESSAGE_LEN = 16 * 1024 * 1024;

export interface Frame {
  channel: number;
  flags: number;
  payload: Uint8Array;
}

export function encodeFrame(frame: Frame, out: ByteWriter): void {
  if (frame.payload.length > MAX_FRAME_PAYLOAD) {
    throw new RangeError(`frame payload of ${frame.payload.length} bytes exceeds ${MAX_FRAME_PAYLOAD}`);
  }
  if ((frame.flags & RESERVED_FLAGS) !== 0 || frame.flags > 0xff) {
    throw new RangeError(`reserved frame flags set: ${frame.flags}`);
  }
  encodeVarint(frame.channel, out);
  out.byte(frame.flags);
  encodeVarint(frame.payload.length, out);
  out.bytes(frame.payload);
}

/**
 * Decodes one frame at `offset`, returning it and the offset after it. Checks run in wire
 * order; `len` is checked against MAX_FRAME_PAYLOAD before any payload is read.
 */
export function decodeFrame(buf: Uint8Array, offset = 0): [frame: Frame, next: number] {
  const [channel, a] = decodeVarint(buf, offset);
  let pos = offset + a;
  const flags = buf[pos];
  if (flags === undefined) throw new DecodeError('truncated');
  pos += 1;
  if ((flags & RESERVED_FLAGS) !== 0) throw new DecodeError('reserved_flags');
  const [len, b] = decodeVarint(buf, pos);
  pos += b;
  if (len > MAX_FRAME_PAYLOAD) throw new DecodeError('frame_too_large');
  if (pos + len > buf.length) throw new DecodeError('truncated');
  return [{ channel, flags, payload: buf.slice(pos, pos + len) }, pos + len];
}

/** Decodes a buffer that holds whole frames only, such as one WebSocket message. */
export function decodeFrames(buf: Uint8Array): Frame[] {
  const frames: Frame[] = [];
  let pos = 0;
  while (pos < buf.length) {
    const [frame, next] = decodeFrame(buf, pos);
    frames.push(frame);
    pos = next;
  }
  return frames;
}

/**
 * Encodes `payload` as one message on `channel`, split into frames of at most
 * MAX_FRAME_PAYLOAD bytes with MORE set on all but the last.
 */
export function encodeMessageFrames(
  channel: number,
  payload: Uint8Array,
  out = new ByteWriter(),
): Uint8Array<ArrayBuffer> {
  let pos = 0;
  do {
    const end = Math.min(pos + MAX_FRAME_PAYLOAD, payload.length);
    const flags = end < payload.length ? FLAG_MORE : 0;
    encodeFrame({ channel, flags, payload: payload.subarray(pos, end) }, out);
    pos = end;
  } while (pos < payload.length);
  return out.finish();
}

/** The bytes `encodeMessageFrames(channel, payload)` writes for a payload of `payloadLength`,
 * without writing them. */
export function encodedMessageLength(channel: number, payloadLength: number): number {
  const header = (len: number) => varintLength(channel) + 1 + varintLength(len);
  const whole = Math.floor(payloadLength / MAX_FRAME_PAYLOAD);
  const rest = payloadLength % MAX_FRAME_PAYLOAD;
  const last = rest > 0 || whole === 0 ? header(rest) : 0;
  return payloadLength + whole * header(MAX_FRAME_PAYLOAD) + last;
}

/** The largest datagram either side sends or takes, the frame's header included: Safari
 * hard-codes 1,024, and the session's own header comes on top. */
export const MAX_DATAGRAM = 1000;

/** One datagram: exactly one whole frame, flags 0, holding `payload` on `channel`. The caller
 * checks its length against its limit and sends it on the stream instead when it is over. */
export function encodeDatagram(channel: number, payload: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new ByteWriter();
  encodeFrame({ channel, flags: 0, payload }, out);
  return out.finish();
}

/** Why a datagram was refused: the receiver closes the connection with 4000. */
export class DatagramError extends Error {}

/**
 * Decodes a datagram: exactly one whole frame, flags 0, of at most MAX_DATAGRAM bytes in all, with
 * nothing after it. Which channel and message it may hold is the receiver's rule.
 */
export function decodeDatagram(buf: Uint8Array): Frame {
  if (buf.length > MAX_DATAGRAM) throw new DatagramError(`${buf.length} bytes is over ${MAX_DATAGRAM}`);
  let frame: Frame;
  let next: number;
  try {
    [frame, next] = decodeFrame(buf);
  } catch (e) {
    if (e instanceof DecodeError) throw new DatagramError(e.code);
    throw e;
  }
  if ((frame.flags & FLAG_MORE) !== 0) throw new DatagramError('a frame with MORE set');
  if (next !== buf.length) throw new DatagramError('bytes after the frame');
  return frame;
}

/** Joins MORE frames into messages, one partial message per channel. */
export class Reassembler {
  readonly #defaultLimit: number;
  readonly #limits = new Map<number, number>();
  readonly #partial = new Map<number, Uint8Array[]>();
  readonly #partialLen = new Map<number, number>();

  constructor(defaultLimit = MAX_MESSAGE_LEN) {
    this.#defaultLimit = Math.min(defaultLimit, MAX_MESSAGE_LEN);
  }

  setLimit(channel: number, limit: number): void {
    this.#limits.set(channel, Math.min(limit, MAX_MESSAGE_LEN));
  }

  limit(channel: number): number {
    return this.#limits.get(channel) ?? this.#defaultLimit;
  }

  /** Adds a frame. Returns the channel's whole message when this frame completes one. */
  push(frame: Frame): Uint8Array | null {
    const buffered = this.#partialLen.get(frame.channel) ?? 0;
    const parts = this.#partial.get(frame.channel) ?? [];
    this.#partial.delete(frame.channel);
    this.#partialLen.delete(frame.channel);
    if (buffered + frame.payload.length > this.limit(frame.channel)) {
      throw new DecodeError('message_too_large');
    }
    parts.push(frame.payload);
    if ((frame.flags & FLAG_MORE) !== 0) {
      this.#partial.set(frame.channel, parts);
      this.#partialLen.set(frame.channel, buffered + frame.payload.length);
      return null;
    }
    if (parts.length === 1) return parts[0]!;
    const out = new Uint8Array(buffered + frame.payload.length);
    let pos = 0;
    for (const part of parts) {
      out.set(part, pos);
      pos += part.length;
    }
    return out;
  }

  isPartial(channel: number): boolean {
    return this.#partial.has(channel);
  }
}
