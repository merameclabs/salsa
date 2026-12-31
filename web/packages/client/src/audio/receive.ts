// What the net worker does with channel 7's frames before it decodes them,
// as pure classes: the order, the losses and the `red` copies; and when the page tells the
// gateway its playout delay.
//
// **Loss:** E is the next `seq` the worklet gets, set by each attachment's first frame. For a
// frame S:
// - S below E: dropped, counted late (a duplicate, or a frame `red` already gave);
// - S equal to E: given, and E becomes S + 1;
// - S above E: each `seq` from E to S − 2 goes as a gap of 20 ms (counted lost); S − 1 goes from
//   `red` if the frame has one (counted recovered), else as a gap too; then S, and E becomes
//   S + 1. At most [`MAX_GAPS`] gaps go for one jump; the rest are counted lost and skipped.

import { MAX_AUDIO_DELAY_MS } from '../swp/feedback.ts';

/** The most gaps one frame's jump plays: a second of silence. */
export const MAX_GAPS = 50;

/** What the worklet is given, in order: a packet to decode, or a gap. */
export type Item =
  | { kind: 'frame'; seq: number; packet: Uint8Array; recovered: boolean }
  | { kind: 'gap'; seq: number };

export class Receiver {
  /** E, or null before the attachment's first frame. */
  #next: number | null = null;
  recovered = 0;
  lost = 0;
  late = 0;

  /** A new attachment: the next frame sets E again, and the counts start at 0. */
  begin(): void {
    this.#next = null;
    this.recovered = 0;
    this.lost = 0;
    this.late = 0;
  }

  /** Frame `seq` with its packet and, if it came with one, the packet of `seq − 1`. */
  receive(seq: number, packet: Uint8Array, red?: Uint8Array): Item[] {
    const next = this.#next;
    if (next !== null && seq < next) {
      this.late += 1;
      return [];
    }
    const out: Item[] = [];
    if (next !== null && seq > next) {
      const missing = seq - 1 - next;
      // Counted at once, not one by one: `seq` is the wire's, and a jump may be of any size.
      this.lost += missing;
      for (let s = next; s < seq - 1 && s - next < MAX_GAPS; s++) out.push({ kind: 'gap', seq: s });
      if (red !== undefined) {
        this.recovered += 1;
        out.push({ kind: 'frame', seq: seq - 1, packet: red, recovered: true });
      } else {
        this.lost += 1;
        if (missing < MAX_GAPS) out.push({ kind: 'gap', seq: seq - 1 });
      }
    }
    out.push({ kind: 'frame', seq, packet, recovered: false });
    this.#next = seq + 1;
    return out;
  }
}

/** A change smaller than this isn't sent. */
const DELAY_STEP_MS = 10;
/** At most one a second. */
const DELAY_EVERY_MS = 1000;

/** When the page sends `AudioDelay`: when it plays the first frame of an attachment, then
 * whenever the value moves 10 ms or more from the last one sent, at most once a second. */
export class DelayReport {
  #sent: number | null = null;
  #sentAt = Number.NEGATIVE_INFINITY;
  /** The last value sent, for the test hook. */
  get last(): number | null {
    return this.#sent;
  }

  /** A new attachment: its first frame sends one at once. */
  begin(): void {
    this.#sent = null;
    this.#sentAt = Number.NEGATIVE_INFINITY;
  }

  /** The delay is `ms` now (`now` in ms): the value to send, or null. */
  update(ms: number, now: number): number | null {
    const value = Math.min(MAX_AUDIO_DELAY_MS, Math.max(0, Math.round(ms)));
    if (this.#sent !== null) {
      if (Math.abs(value - this.#sent) < DELAY_STEP_MS) return null;
      if (now - this.#sentAt < DELAY_EVERY_MS) return null;
    }
    this.#sent = value;
    this.#sentAt = now;
    return value;
  }
}
