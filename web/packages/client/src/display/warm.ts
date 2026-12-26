// The codecs, warmed while a desktop's first bytes are on their way.
//
// An rdp desktop's first frame is a whole screen of codec payloads, and it is the first thing this
// worker's unpacker and decoders ever run: the browser compiles them as they go, slowly at first,
// and the frame takes half as long again as the same frame a second later. But the worker has
// nothing to do from the session's `Open` until the target has signed the person in, and that is
// a tenth of a second at least. So it spends a little of that on `WARM_STREAM`, a short packed
// stream of planar tiles like a desktop's, unpacked and decoded over and over with an unpacker
// and decoders of its own: by the first real message the browser has that code compiled well.
//
// It costs `WARM_MS` of this thread, in turns of `TURN_MS` with the thread given back between
// them, and it ends the moment the attachment begins. It draws nothing and keeps nothing. It
// starts `WARM_AFTER_MS` after the `Open`, once the open's own first work is done: the page's
// start and the net worker's handshake, and on a machine that is the gateway's too (the bench's)
// the session's start and the target's connect, which a warm-up beside them made 3 ms longer.

import { decodeDisplay } from '../swp/index.ts';
import { Decoders } from './codecs/salsa_codecs.js';
import { Unpacker } from './unpack.ts';

/** The most of this thread a warm-up takes, in ms. */
export const WARM_MS = 16;
/** One turn's share of it. */
export const TURN_MS = 2;
/** How long after its `Open` a warm-up starts, in ms. */
export const WARM_AFTER_MS = 50;

/** A packed display stream (`unpack.ts`) of six 64 × 64 planar tiles, each `Packed` in base64:
 * a gradient, text on a dark ground, a flat panel with an edge, noise, and the first two again
 * with a change, so that zstd's matches and its tables' kinds are all in it. `warm.test.ts`
 * makes the tiles, checks this is their stream, and prints it again when one changes. */
export const WARM_STREAM: readonly string[] = [
  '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',
];

/** The stream's `Packed` messages. */
export function warmStream(): Uint8Array[] {
  return WARM_STREAM.map((packed) => Uint8Array.from(atob(packed), (c) => c.charCodeAt(0)));
}

/** One pass: the stream unpacked by a new unpacker, and each tile decoded. Returns the pixels'
 * bytes, all told. */
export function warmPass(stream: Uint8Array[], decoders: Decoders): number {
  const unpacker = new Unpacker();
  let bytes = 0;
  try {
    for (const packed of stream) {
      const m = decodeDisplay(unpacker.unpack(packed));
      if (m.type === 'Codec') bytes += decoders.decode(m.codec, m.width, m.height, m.payload).length;
    }
  } finally {
    unpacker.end();
  }
  return bytes;
}

/** Warms the codecs: from `WARM_AFTER_MS` on, turns of passes until `WARM_MS` are spent or
 * `over()` says the attachment has begun. `later` runs a turn after `ms`, and so gives the
 * thread back between turns. */
export function warmUp(
  over: () => boolean,
  later: (turn: () => void, ms: number) => void = (turn, ms) => void setTimeout(turn, ms),
  now: () => number = () => performance.now(),
): void {
  const stream = warmStream();
  let spent = 0;
  const turn = (): void => {
    if (over()) return;
    const from = now();
    const decoders = new Decoders();
    try {
      do warmPass(stream, decoders);
      while (now() - from < TURN_MS);
    } catch {
      // The stream is this file's own: a pass that fails warms nothing more, and breaks nothing.
      return;
    } finally {
      decoders.free();
    }
    spent += now() - from;
    if (spent < WARM_MS) later(turn, 0);
  };
  later(turn, WARM_AFTER_MS);
}
