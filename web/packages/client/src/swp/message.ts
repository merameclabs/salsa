// The message layout every channel shares: `msg_type: varint`, then fields, each
// `tag: varint | len: varint | value`. Encoders write fields in ascending tag order; decoders
// accept any order, ignore unknown tags and reject duplicate known tags. Decoding is one pass in
// wire order and the first problem found is the error (crates/salsa-proto/README.md §5).

import { ByteWriter } from './bytes.ts';
import { DecodeError } from './errors.ts';
import { decodeVarint, encodeVarint } from './varint.ts';

// (Pure: a bundle that encodes no string, the page's, leaves it out.)
const utf8Encoder = /* @__PURE__ */ new TextEncoder();
// fatal: reject invalid UTF-8 like Rust's String::from_utf8; ignoreBOM: keep a leading U+FEFF.
const utf8Decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });

/** A string's length in UTF-8 bytes, without encoding it (a lone surrogate is U+FFFD's 3). */
export function utf8Length(s: string): number {
  let bytes = 0;
  for (const point of s) {
    const c = point.codePointAt(0)!;
    bytes += c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
  }
  return bytes;
}

export class MessageWriter {
  readonly #out = new ByteWriter();
  #lastTag = -1;

  constructor(msgType: number) {
    encodeVarint(msgType, this.#out);
  }

  field(tag: number, value: Uint8Array): this {
    if (tag <= this.#lastTag) {
      throw new RangeError(`fields must be written in ascending tag order (tag ${tag} after ${this.#lastTag})`);
    }
    this.#lastTag = tag;
    encodeVarint(tag, this.#out);
    encodeVarint(value.length, this.#out);
    this.#out.bytes(value);
    return this;
  }

  uint(tag: number, value: number): this {
    const v = new ByteWriter();
    encodeVarint(value, v);
    return this.field(tag, v.finish());
  }

  /** A sint: a signed integer, zigzag-encoded into one varint. */
  sint(tag: number, value: number): this {
    return this.uint(tag, value < 0 ? -2 * value - 1 : 2 * value);
  }

  uints(tag: number, values: readonly number[]): this {
    const v = new ByteWriter();
    for (const value of values) encodeVarint(value, v);
    return this.field(tag, v.finish());
  }

  string(tag: number, value: string): this {
    return this.field(tag, utf8Encoder.encode(value));
  }

  /** A strings: each string's varint byte length, then its UTF-8. */
  strings(tag: number, values: readonly string[]): this {
    const v = new ByteWriter();
    for (const value of values) {
      const encoded = utf8Encoder.encode(value);
      encodeVarint(encoded.length, v);
      v.bytes(encoded);
    }
    return this.field(tag, v.finish());
  }

  bytes(tag: number, value: Uint8Array): this {
    return this.field(tag, value);
  }

  bool(tag: number, value: boolean): this {
    return this.field(tag, Uint8Array.of(value ? 1 : 0));
  }

  finish(): Uint8Array {
    return this.#out.finish();
  }
}

/** Splits a payload into its message type and its raw fields, in wire order. */
export function readMessage(payload: Uint8Array): [msgType: number, fields: Iterable<[tag: number, value: Uint8Array]>] {
  const [msgType, used] = decodeVarint(payload, 0);
  function* fields(): Generator<[number, Uint8Array]> {
    let pos = used;
    while (pos < payload.length) {
      const [tag, a] = decodeVarint(payload, pos);
      const [len, b] = decodeVarint(payload, pos + a);
      const start = pos + a + b;
      if (start + len > payload.length) throw new DecodeError('truncated');
      yield [tag, payload.subarray(start, start + len)];
      pos = start + len;
    }
  }
  return [msgType, fields()];
}

/** Stores a known field's value, rejecting a duplicate before decoding the value. */
export function put<T>(slots: Map<number, T>, tag: number, raw: Uint8Array, decode: (raw: Uint8Array) => T): void {
  if (slots.has(tag)) throw new DecodeError('duplicate_field');
  slots.set(tag, decode(raw));
}

/** Collects the known fields of a message, by tag, in one pass in wire order. */
export function collect(
  fields: Iterable<[number, Uint8Array]>,
  decoders: Record<number, (raw: Uint8Array) => unknown>,
): Map<number, unknown> {
  const slots = new Map<number, unknown>();
  for (const [tag, raw] of fields) {
    const decode = decoders[tag];
    if (decode !== undefined) put(slots, tag, raw, decode);
  }
  return slots;
}

export function required<T>(value: T | undefined): T {
  if (value === undefined) throw new DecodeError('missing_field');
  return value;
}

/** A uint: one varint that fills the value exactly, in any valid form. */
export function uint(raw: Uint8Array): number {
  let decoded: [number, number];
  try {
    decoded = decodeVarint(raw, 0);
  } catch {
    throw new DecodeError('invalid_value');
  }
  if (decoded[1] !== raw.length) throw new DecodeError('invalid_value');
  return decoded[0];
}

/** A sint: a uint holding a zigzag-encoded signed integer (n ≥ 0 as 2n, n < 0 as −2n − 1). */
export function sint(raw: Uint8Array): number {
  const n = uint(raw);
  return n % 2 === 0 ? n / 2 : -(n + 1) / 2;
}

/** A uint decoder that takes `min`–`max` only. */
export function ranged(min: number, max: number): (raw: Uint8Array) => number {
  return (raw) => {
    const n = uint(raw);
    if (n < min || n > max) throw new DecodeError('invalid_value');
    return n;
  };
}

/** A uints: zero or more concatenated varints that fill the value exactly. */
export function uints(raw: Uint8Array): number[] {
  const values: number[] = [];
  let pos = 0;
  while (pos < raw.length) {
    let decoded: [number, number];
    try {
      decoded = decodeVarint(raw, pos);
    } catch {
      throw new DecodeError('invalid_value');
    }
    values.push(decoded[0]);
    pos += decoded[1];
  }
  return values;
}

export function string(raw: Uint8Array): string {
  try {
    return utf8Decoder.decode(raw);
  } catch {
    throw new DecodeError('invalid_utf8');
  }
}

/**
 * A strings: zero or more strings, each a varint byte length and that many bytes of UTF-8, filling
 * the value exactly. Elements are checked in order: a length (or its varint) that runs past the
 * end is invalid_value, and bytes that aren't UTF-8 are invalid_utf8.
 */
export function strings(raw: Uint8Array): string[] {
  const values: string[] = [];
  let pos = 0;
  while (pos < raw.length) {
    let decoded: [number, number];
    try {
      decoded = decodeVarint(raw, pos);
    } catch {
      throw new DecodeError('invalid_value');
    }
    const [len, used] = decoded;
    const start = pos + used;
    if (start + len > raw.length) throw new DecodeError('invalid_value');
    values.push(string(raw.subarray(start, start + len)));
    pos = start + len;
  }
  return values;
}

export function bytes(raw: Uint8Array): Uint8Array {
  return raw.slice();
}

/** A byte string that mustn't be empty. */
export function nonEmptyBytes(raw: Uint8Array): Uint8Array {
  if (raw.length === 0) throw new DecodeError('invalid_value');
  return bytes(raw);
}

/** `n` if it's within `min`–`max`. */
export function inRange(n: number, min: number, max: number): number {
  if (n < min || n > max) throw new DecodeError('invalid_value');
  return n;
}

/** A uint of at least 1. */
export const positive = (raw: Uint8Array): number => inRange(uint(raw), 1, Number.MAX_SAFE_INTEGER);

export function bool(raw: Uint8Array): boolean {
  if (raw.length === 1 && (raw[0] === 0 || raw[0] === 1)) return raw[0] === 1;
  throw new DecodeError('invalid_value');
}
