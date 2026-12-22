// QUIC variable-length integers (RFC 9000 §16): a 2-bit length prefix, then 6, 14, 30 or 62
// bits of big-endian value in 1, 2, 4 or 8 bytes. Encoders emit the shortest form; decoders
// accept any valid form.
//
// Values are JavaScript numbers, so this port handles values up to 2^53-1. Decoding a larger
// value is `invalid_value` (crates/salsa-proto/README.md §1).

import { ByteWriter } from './bytes.ts';
import { DecodeError } from './errors.ts';

export const MAX_VARINT = Number.MAX_SAFE_INTEGER;

const TWO_32 = 2 ** 32;

export function varintLength(value: number): 1 | 2 | 4 | 8 {
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new RangeError(`varint value out of range: ${value}`);
  }
  if (value < 0x40) return 1;
  if (value < 0x4000) return 2;
  if (value < 0x40000000) return 4;
  return 8;
}

export function encodeVarint(value: number, out: ByteWriter): void {
  switch (varintLength(value)) {
    case 1:
      out.byte(value);
      break;
    case 2:
      out.byte(0x40 | (value >>> 8));
      out.byte(value & 0xff);
      break;
    case 4:
      out.byte(0x80 | (value >>> 24));
      out.byte((value >>> 16) & 0xff);
      out.byte((value >>> 8) & 0xff);
      out.byte(value & 0xff);
      break;
    case 8: {
      const hi = Math.floor(value / TWO_32);
      const lo = value % TWO_32;
      out.byte(0xc0 | (hi >>> 24));
      out.byte((hi >>> 16) & 0xff);
      out.byte((hi >>> 8) & 0xff);
      out.byte(hi & 0xff);
      out.byte(lo >>> 24);
      out.byte((lo >>> 16) & 0xff);
      out.byte((lo >>> 8) & 0xff);
      out.byte(lo & 0xff);
      break;
    }
  }
}

/** Decodes one varint at `offset`, returning the value and the bytes it used. */
export function decodeVarint(buf: Uint8Array, offset = 0): [value: number, length: number] {
  const first = buf[offset];
  if (first === undefined) throw new DecodeError('truncated');
  const length = 1 << (first >> 6);
  if (offset + length > buf.length) throw new DecodeError('truncated');
  if (length === 8) {
    const hi =
      ((first & 0x3f) << 24) |
      (buf[offset + 1]! << 16) |
      (buf[offset + 2]! << 8) |
      buf[offset + 3]!;
    const lo =
      ((buf[offset + 4]! << 24) | (buf[offset + 5]! << 16) | (buf[offset + 6]! << 8) | buf[offset + 7]!) >>>
      0;
    const value = hi * TWO_32 + lo;
    if (!Number.isSafeInteger(value)) throw new DecodeError('invalid_value');
    return [value, 8];
  }
  let value = first & 0x3f;
  for (let i = 1; i < length; i++) value = value * 256 + buf[offset + i]!;
  return [value, length];
}
