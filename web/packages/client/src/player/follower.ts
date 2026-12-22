// What a desktop's player follows through a recording's event records, as it is at the position:
// the fields it greys (blanks.ts), the agent's marks (marks.ts). A seek feeds the picture only to
// its newest `FrameEnd` at or before the target, and the records after it wait for playback; what
// is followed is as it is at the target (`ahead`), and playback doesn't take those records again
// (`pass`).

import { Kind, type RecordEntry } from '../records.ts';

export abstract class Follower {
  /** How many of the queue's first records `ahead` took already. */
  #ahead = 0;

  /** Takes the next record: whether what is followed changed. */
  abstract take(r: RecordEntry): boolean;

  /** Forgets what was followed. */
  protected abstract reset(): void;

  /** A seek to `t_us`: takes the records of `queue` (those not passed yet, in stored order) at or
   * before it that it didn't take already. Whether what is followed changed. */
  ahead(queue: readonly RecordEntry[], t_us: number): boolean {
    let changed = false;
    for (; this.#ahead < queue.length && queue[this.#ahead]!.t_us <= t_us; this.#ahead++) {
      if (this.take(queue[this.#ahead]!)) changed = true;
    }
    return changed;
  }

  /** The records passed, off the queue's front in order: takes those `ahead` didn't. Whether what
   * is followed changed. */
  pass(records: readonly RecordEntry[]): boolean {
    const skip = Math.min(this.#ahead, records.length);
    this.#ahead -= skip;
    let changed = false;
    for (let i = skip; i < records.length; i++) if (this.take(records[i]!)) changed = true;
    return changed;
  }

  /** Nothing followed: a new stream's start. */
  clear(): void {
    this.reset();
    this.#ahead = 0;
  }
}

/** An `event` record's JSON object, or null. */
export function eventOf(r: RecordEntry): Record<string, unknown> | null {
  if (r.kind !== Kind.event) return null;
  let v: unknown;
  try {
    v = JSON.parse(new TextDecoder().decode(r.payload));
  } catch {
    return null;
  }
  return typeof v === 'object' && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
}
