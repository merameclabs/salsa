// zstd-raw payloads: one zstd frame whose content is a rect's pixels. The
// display worker decompresses each into exactly the rect's size, with fzstd, and trusts no size
// it hasn't checked: the frame must state its content size, equal to the rect's, and its window
// can be no larger than that (or 1 MiB), so nothing larger is ever allocated.

import { Decompress } from 'fzstd';

/** A zstd frame's first four bytes, little-endian. */
export const MAGIC = 0xfd2fb528;
/** The most window a frame may ask for beyond its content, and a packed stream at all
 * (`unpack.ts`). */
export const MAX_WINDOW = 1024 * 1024;

/** The window a frame header's window descriptor, byte `wd`, states. */
export function descriptorWindow(wd: number): number {
  const base = 2 ** (10 + (wd >> 3));
  return base + (base / 8) * (wd & 7);
}

/** The content size and window a frame's header states, or `null` for one that isn't exactly one
 * zstd frame, with a content size and no dictionary: its blocks' headers are walked to its end,
 * which must be the payload's. */
export function frameHeader(payload: Uint8Array): { contentSize: number; window: number } | null {
  if (payload.length < 6) return null;
  const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
  if (view.getUint32(0, true) !== MAGIC) return null;
  const fhd = payload[4]!;
  const fcsFlag = fhd >> 6;
  const singleSegment = (fhd >> 5) & 1;
  const reserved = (fhd >> 3) & 1;
  const dictionary = fhd & 3;
  if (reserved !== 0 || dictionary !== 0) return null;
  let pos = 5;
  let window = 0;
  const checksum = (fhd >> 2) & 1;
  if (singleSegment === 0) window = descriptorWindow(payload[pos++]!);
  const size = fcsFlag === 0 ? singleSegment : [0, 2, 4, 8][fcsFlag]!;
  if (size === 0 || pos + size > payload.length) return null;
  let contentSize: number;
  switch (size) {
    case 1:
      contentSize = payload[pos]!;
      break;
    case 2:
      contentSize = view.getUint16(pos, true) + 256;
      break;
    case 4:
      contentSize = view.getUint32(pos, true);
      break;
    default:
      contentSize = Number(view.getBigUint64(pos, true));
  }
  pos += size;
  // The blocks: 3 bytes each (last, type, size), then the size's bytes, or 1 for RLE.
  for (;;) {
    if (pos + 3 > payload.length) return null;
    const head = payload[pos]! | (payload[pos + 1]! << 8) | (payload[pos + 2]! << 16);
    const last = head & 1;
    const type = (head >> 1) & 3;
    if (type === 3) return null;
    pos += 3 + (type === 1 ? 1 : head >>> 3);
    if (last === 1) break;
  }
  if (pos + 4 * checksum !== payload.length) return null;
  return { contentSize, window: singleSegment === 1 ? contentSize : window };
}

/** The payload's content, exactly `size` bytes, or `null` if it isn't one zstd frame of exactly
 * that content. */
export function decompressExact(payload: Uint8Array, size: number): Uint8Array | null {
  const header = frameHeader(payload);
  if (header === null || header.contentSize !== size || header.window > Math.max(size, MAX_WINDOW)) {
    return null;
  }
  const out = new Uint8Array(size);
  let at = 0;
  let over = false;
  try {
    const d = new Decompress((chunk) => {
      if (at + chunk.length > size) {
        over = true;
        return;
      }
      out.set(chunk, at);
      at += chunk.length;
    });
    d.push(payload, true);
  } catch {
    return null;
  }
  return !over && at === size ? out : null;
}
