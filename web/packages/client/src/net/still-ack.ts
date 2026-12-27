// An `echo_ack` that comes alone. Above an 8 ms round trip the controller numbers its keys, and
// the server acknowledges each with the next diff, or when none goes in time (50 ms after a key
// the page can't predict, 250 ms after one it can) in a diff of its own that changes nothing,
// only placing the cursor where it is. While no
// prediction is shown (typeahead's display is off: an SRTT of 16 ms or less), nothing waits on
// that ack but bookkeeping, and bringing it to the page at once cost a message to the page's
// thread, its handling there, and a message back for the diff's `Ack`: about 2 ms of a browser's
// time for each key typed.
//
// `StillAcks` tells such a diff from any other, in the net worker, from the bytes alone: the
// gateway ends every diff with the cursor's place (`salsa-term`'s `encode.rs`, `finish`), so a
// diff that is nothing but the same place as the last diff ended with, on the same screen, moves
// nothing. Its ack is held, with the time it came, and goes to the page ahead of the next diff that
// does, or after [`HOLD_MS`] if none comes (a timer set only while an ack is held, so a terminal
// nobody types at has none); the net worker acknowledges the diff itself. The page judges a held
// ack as of the time it came, against the screen it came to. While predictions are shown every
// diff goes to the page as it comes: a shown prediction is confirmed or rolled back by its ack,
// at once.
//
// Pure, with no DOM, so node --test runs it.

import type { Diff } from '../swp/terminal.ts';
import { SRTT_TRIGGER_HIGH, SRTT_TRIGGER_LOW } from '../typeahead.ts';

/** What a diff ends with: the cursor's place, then its visibility and shape when they changed. */
const ENDS_WITH_PLACE = /(\x1b\[(?:\d+(?:;\d+)?)?H)(?:\x1b\[\?25[hl])?(?:\x1b\[\d+ q)?$/;
/** A diff that only places the cursor. */
const PLACE_ONLY = /^\x1b\[(?:\d+(?:;\d+)?)?H$/;
/** The most of a diff's end that is looked at: a place, a visibility and a shape fit in it. */
const TAIL = 40;

/** A diff as the page gets it. `still`: it changes nothing the page has (it only places the
 * cursor where the last diff left it), so the page needn't write it or ask for a frame. */
export type DiffFields = Omit<Diff, 'type'> & { still?: boolean };

/** The longest an ack is held with no diff to go ahead of: under the 2 s at which the page gives
 * a prediction up as unjudged (typeahead.ts's `EXPIRY_MIN_MS`). */
export const HOLD_MS = 1000;

/** An ack that was held: the input's `seq`, and when the worker got it (ms since the Unix epoch,
 * `performance.timeOrigin + performance.now()`, which is the same instant on any thread). */
export interface HeldAck {
  seq: number;
  at: number;
}

/** `setTimeout` and `clearTimeout`, or a test's. */
export interface Timers {
  set(f: () => void, ms: number): unknown;
  clear(timer: unknown): void;
}

function latin1(bytes: Uint8Array): string {
  return String.fromCharCode(...bytes);
}

export class StillAcks {
  readonly #handOver: (acks: HeldAck[]) => void;
  readonly #now: () => number;
  readonly #timers: Timers;
  /** Whether acks go to the page as they come: while a prediction could be shown. Not before
   * the first round trip is known, as the page shows none before it. */
  #prompt = false;
  /** The screen the page's emulator is on, and where the last diff it got left the cursor. */
  #screen: { epoch: number; cols: number; rows: number; place: string | null } | null = null;
  /** The acks held, oldest first, and the timer that hands them over if no diff does. */
  #held: HeldAck[] = [];
  #timer: unknown = null;

  /** `handOver` gives the page acks with no diff: when their hold runs out, or predictions are
   * shown again. `now` is the worker's clock, in ms since the Unix epoch. */
  constructor(handOver: (acks: HeldAck[]) => void, now: () => number, timers: Timers = { set: (f, ms) => setTimeout(f, ms), clear: (t) => clearTimeout(t as ReturnType<typeof setTimeout>) }) {
    this.#handOver = handOver;
    this.#now = now;
    this.#timers = timers;
  }

  /**
   * The round trip the page was just told (`srttMs`): whether it could show predictions is the
   * page's own rule (typeahead.ts: on above an SRTT of 16 ms, off at 8 ms or below, and never
   * before a first sample), kept here too, so that the page needn't tell. Where the page shows
   * none for another reason (it isn't the session's controller), no ack comes at all. When
   * predictions could be shown again, what is held is handed over at once.
   */
  srtt(srttMs: number): void {
    if (srttMs > SRTT_TRIGGER_HIGH) this.setPrompt(true);
    else if (srttMs <= SRTT_TRIGGER_LOW) this.setPrompt(false);
  }

  /** Whether acks go to the page as they come. */
  setPrompt(prompt: boolean): void {
    this.#prompt = prompt;
    if (prompt) this.#release(true);
  }

  /**
   * A diff from the server. Null: it changes nothing and its ack is held; the caller sends its
   * `Ack` and gives the page nothing. Otherwise it goes to the page, after the acks returned
   * (those held, oldest first; often none).
   */
  take(diff: DiffFields): HeldAck[] | null {
    const s = this.#screen;
    const still =
      s !== null &&
      s.place !== null &&
      !diff.full &&
      diff.colors === undefined &&
      diff.gap === undefined &&
      diff.epoch === s.epoch &&
      diff.cols === s.cols &&
      diff.rows === s.rows &&
      diff.data.length <= TAIL &&
      PLACE_ONLY.test(latin1(diff.data)) &&
      latin1(diff.data) === s.place;
    if (still && this.#prompt) {
      // Predictions can be shown: it goes to the page, which is told it changes nothing, and so
      // asks for no frame.
      diff.still = true;
      return [];
    }
    if (still) {
      if (diff.echo_ack !== undefined) {
        this.#held.push({ seq: diff.echo_ack, at: this.#now() });
        this.#timer ??= this.#timers.set(() => {
          this.#timer = null;
          this.#release(true);
        }, HOLD_MS);
      }
      return null;
    }
    // A full diff starts the page's predictions again: what was held is theirs no more.
    const held = diff.full ? [] : this.#held;
    this.#release(false);
    const end = ENDS_WITH_PLACE.exec(latin1(diff.data.subarray(Math.max(0, diff.data.length - TAIL))));
    this.#screen = { epoch: diff.epoch, cols: diff.cols, rows: diff.rows, place: end === null ? null : end[1]! };
    return held;
  }

  /** A new attachment: nothing is known of the page's screen, and nothing is held. */
  reset(): void {
    this.#screen = null;
    this.#release(false);
  }

  /** Nothing is held from here on: handed over, or dropped. */
  #release(handOver: boolean): void {
    if (this.#timer !== null) this.#timers.clear(this.#timer);
    this.#timer = null;
    const held = this.#held;
    this.#held = [];
    if (handOver && held.length > 0) this.#handOver(held);
  }
}
