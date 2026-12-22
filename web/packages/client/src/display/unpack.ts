// Packed display messages (README §6b, `Packed`): the
// page asks for `pack: zstd`, and the edge sends a codec payload that repeats itself (RDP's
// ClearCodec, Planar, Progressive, Alpha and uncompressed) as the next bytes of one zstd stream for
// the attachment, flushed at each message. The display worker unpacks each as it comes, before
// anything else sees the stream, with a decoder that lives as long as the attachment.
//
// The edge is trusted, but what it packed came from a target: the stream's window is held to
// 1 MiB (the edge's is 256 KiB), a `Packed` must give exactly one whole message of at most
// `MAX_MESSAGE` there and then, and anything else breaks the stream.

import { Decompress } from 'fzstd';

import { DisplayMsgType, decodeDisplay } from '../swp/index.ts';
import { MAGIC, MAX_WINDOW, descriptorWindow } from './zstd.ts';

/** The largest message a `Packed` may carry: channel 16's reassembly limit. */
export const MAX_MESSAGE = 1024 * 1024;

/** A `Packed` message that doesn't unpack to one message. */
export class UnpackError extends Error {}

/** Whether `payload` is a `Packed` message: its type, one byte. */
export function isPacked(payload: Uint8Array): boolean {
  return payload[0] === DisplayMsgType.Packed;
}

/** The window a zstd frame's header states, or `null` for one that isn't a frame of the kind a
 * stream starts with: no dictionary, and a window descriptor (no single segment). */
export function streamWindow(data: Uint8Array): number | null {
  if (data.length < 6) return null;
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  if (view.getUint32(0, true) !== MAGIC) return null;
  const fhd = data[4]!;
  const singleSegment = (fhd >> 5) & 1;
  const reserved = (fhd >> 3) & 1;
  const dictionary = fhd & 3;
  if (singleSegment !== 0 || reserved !== 0 || dictionary !== 0) return null;
  return descriptorWindow(data[5]!);
}

/** One attachment's stream. */
export class Unpacker {
  #stream: Decompress | null = null;
  #chunks: Uint8Array[] = [];
  #size = 0;

  /** The message `payload` (a `Packed`) carries. Throws `UnpackError`, after which the stream
   * is no use: the attachment's display is broken. */
  unpack(payload: Uint8Array): Uint8Array {
    const m = decodeDisplay(payload);
    if (m.type !== 'Packed') throw new UnpackError('not a Packed message');
    if (this.#stream === null) {
      const window = streamWindow(m.data);
      if (window === null) throw new UnpackError("a stream that doesn't start with a zstd frame of its kind");
      if (window > MAX_WINDOW) throw new UnpackError(`a stream whose window is ${window} bytes`);
      this.#stream = new Decompress((chunk) => {
        this.#size += chunk.length;
        if (this.#size <= MAX_MESSAGE) this.#chunks.push(chunk);
      });
    }
    this.#chunks = [];
    this.#size = 0;
    try {
      this.#stream.push(m.data);
    } catch (e) {
      throw new UnpackError(`a stream that doesn't unpack: ${e instanceof Error ? e.message : String(e)}`);
    }
    if (this.#size === 0) throw new UnpackError("a Packed message that isn't a whole message");
    if (this.#size > MAX_MESSAGE) throw new UnpackError(`a Packed message of ${this.#size} bytes`);
    // fzstd's chunks can be views of its window: the message is a copy of the page's own.
    const out = this.#chunks.length === 1 ? this.#chunks[0]!.slice() : concat(this.#chunks, this.#size);
    this.#chunks = [];
    // A Packed never carries another.
    if (isPacked(out)) throw new UnpackError('a Packed message inside another');
    return out;
  }
}

function concat(chunks: Uint8Array[], size: number): Uint8Array {
  const out = new Uint8Array(size);
  let pos = 0;
  for (const c of chunks) {
    out.set(c, pos);
    pos += c.length;
  }
  return out;
}
