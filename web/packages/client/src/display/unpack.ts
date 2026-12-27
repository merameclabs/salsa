// Packed display messages (README §6b, `Packed`): the
// page asks for `pack: zstd`, and the edge sends a codec payload that repeats itself (RDP's
// ClearCodec, Planar, Progressive, Alpha and uncompressed) as the next bytes of one zstd stream for
// the attachment, flushed at each message. The display worker unpacks each as it comes, before
// anything else sees the stream, with a decoder that lives as long as the attachment: the codecs'
// WebAssembly's (`crates/salsa-codecs/src/unpack.rs`), which every payload a `Packed` carries
// needs anyway. A full-screen update comes as hundreds of messages, and a JavaScript decoder
// spent longer unpacking them than the codecs did decoding them, the opener's first frame most
// of all.
//
// The edge is trusted, but what it packed came from a target: the stream's window is held to
// 1 MiB (the edge's is 256 KiB), a `Packed` must give exactly one whole message of at most
// `MAX_MESSAGE` there and then, and anything else breaks the stream.

import { DisplayMsgType, decodeDisplay } from '../swp/index.ts';
import { Unpack } from './codecs/salsa_codecs.js';
import { unpackParts } from './tiles.ts';
import { MAGIC, descriptorWindow } from './zstd.ts';

/** The largest window a stream may state: 2 MiB, what the codecs' decoder takes. */
export const MAX_STREAM_WINDOW = 2 * 1024 * 1024;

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

/** One attachment's stream. The codecs' WebAssembly is loaded before its first message: a
 * desktop attachment begins once the page knows what its display worker can do. */
export class Unpacker {
  #stream: Unpack | null = null;

  /** The messages `payload` (a `Packed`) carries: one, or as many as its `count` says. Throws
   * `UnpackError`, after which the stream is no use: the attachment's display is broken. */
  unpackAll(payload: Uint8Array): Uint8Array[] {
    const m = decodeDisplay(payload);
    const out = this.unpack(payload);
    if (m.type !== 'Packed' || m.count === undefined) return [out];
    let parts: Uint8Array[];
    try {
      parts = unpackParts(out, 'a packed message');
    } catch (e) {
      throw new UnpackError(e instanceof Error ? e.message : String(e));
    }
    if (parts.length !== m.count) throw new UnpackError(`a Packed of ${parts.length} messages that says ${m.count}`);
    if (parts.some((part) => part.length === 0 || isPacked(part))) throw new UnpackError('a Packed message inside another');
    return parts;
  }

  /** What `payload` (a `Packed`) unpacks to: its one message, or its many with their lengths
   * (`unpackAll`). */
  unpack(payload: Uint8Array): Uint8Array {
    const m = decodeDisplay(payload);
    if (m.type !== 'Packed') throw new UnpackError('not a Packed message');
    if (this.#stream === null) {
      const window = streamWindow(m.data);
      if (window === null) throw new UnpackError("a stream that doesn't start with a zstd frame of its kind");
      if (window > MAX_STREAM_WINDOW) throw new UnpackError(`a stream whose window is ${window} bytes`);
      this.#stream = new Unpack();
    }
    let out: Uint8Array;
    try {
      // The page's own copy, not a view of the decoder's memory.
      out = this.#stream.unpack(m.data, MAX_MESSAGE);
    } catch (e) {
      throw new UnpackError(`a stream that doesn't unpack: ${e instanceof Error ? e.message : String(e)}`);
    }
    // A Packed never carries another.
    if (m.count === undefined && isPacked(out)) throw new UnpackError('a Packed message inside another');
    return out;
  }

  /** The attachment is over: the stream's memory, its window, goes back to the codecs. */
  end(): void {
    this.#stream?.free();
    this.#stream = null;
  }
}
