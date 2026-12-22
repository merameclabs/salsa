// The marks an agent drew on a desktop, as its recording keeps them:
// the player draws them over the picture as the watching tab did, with the same layer (marks.ts).
//
// - an `event` record `{"event": "mark", "id", "type", "rect": {x, y, width, height}, "label",
//   "text", "screen": {width, height}, …}` (screen pixels) shows a mark from there;
//   `{"event": "mark_ended", "ids", "why"}` ends those it names, and the recording's `end` event
//   (the session closed) ends them all (crates/salsa-rec's `marks`).
// - A stream from a time carries, before its `Epoch`, the `mark` of each mark still shown there,
//   so a seek draws them from its start; a seek's marks are those at its target (follower.ts).
// - At most `MAX_MARKS` at once: one more ends the oldest.

import type { RecordEntry } from '../records.ts';
import { MARK_KINDS, MAX_MARKS, type MarkKind, type Marks } from '../swp/index.ts';
import { Follower, eventOf } from './follower.ts';

/** One mark shown, as its `mark` event has it. */
interface Mark {
  id: number;
  kind: MarkKind;
  rect: [number, number, number, number];
  label: string;
  text: string;
  screen: [number, number];
}

const isPixel = (v: unknown): v is number => typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= 0xffff;

/** A `mark` event's mark, or null when it isn't one. */
function markOf(v: Record<string, unknown>): Mark | null {
  const { id, type, rect, label, text, screen } = v;
  if (typeof id !== 'number' || !Number.isSafeInteger(id) || id < 0) return null;
  const kind = MARK_KINDS.find((k) => k === type);
  if (kind === undefined || typeof label !== 'string' || typeof text !== 'string') return null;
  if (typeof rect !== 'object' || rect === null || typeof screen !== 'object' || screen === null) return null;
  const r = rect as Record<string, unknown>;
  const s = screen as Record<string, unknown>;
  const place = [r['x'], r['y'], r['width'], r['height']];
  const size = [s['width'], s['height']];
  if (!place.every(isPixel) || !size.every((n) => isPixel(n) && n > 0)) return null;
  return { id, kind, rect: place as Mark['rect'], label, text, screen: size as Mark['screen'] };
}

/** The agent's marks shown at a point in a recording, oldest first. */
export class Marked extends Follower {
  #open: Mark[] = [];

  /** The marks shown now, as the watching tab's `Marks`: on the newest mark's screen (a change of
   * the screen's size ends the older ones), or none. */
  get marks(): Marks | null {
    const newest = this.#open.at(-1);
    if (newest === undefined) return null;
    const open = this.#open;
    return {
      type: 'Marks',
      screen: [...newest.screen],
      ids: open.map((m) => m.id),
      kinds: open.map((m) => m.kind),
      rects: open.flatMap((m) => m.rect),
      labels: open.map((m) => m.label),
      texts: open.map((m) => m.text),
    };
  }

  take(r: RecordEntry): boolean {
    const v = eventOf(r);
    switch (v?.['event']) {
      case 'mark': {
        const mark = markOf(v);
        if (mark === null || this.#open.some((m) => m.id === mark.id)) return false;
        if (this.#open.length === MAX_MARKS) this.#open.shift();
        this.#open.push(mark);
        return true;
      }
      case 'mark_ended': {
        const ids = v['ids'];
        if (!Array.isArray(ids)) return false;
        const before = this.#open.length;
        this.#open = this.#open.filter((m) => !ids.includes(m.id));
        return this.#open.length !== before;
      }
      case 'end': {
        const any = this.#open.length > 0;
        this.#open = [];
        return any;
      }
      default:
        return false;
    }
  }

  protected reset(): void {
    this.#open = [];
  }
}
