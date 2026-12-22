// What a desktop's player greys:
// what the edge greyed in the agent's screens. The raw
// display stream shows the desktop as it drew it (a field's dots, a terminal's echo of the secret);
// the player paints over it, as `salsa replay`'s video does (crates/salsa-rec's `blanks`):
//
// - an `event` record `{"event": "secret_typed", "region": {x, y, width, height}}` (screen pixels)
//   greys the field from there, where it was typed; `{"event": "secret_field_gone", "region"}`
//   (the field as typed), which the edge records where its blank ended, ends it. A field typed
//   again is one blank.
// - `{"event": "secret_blanks", "fields": [region…], "inks": [region…]}` is what an agent's screen
//   greyed: the fields where they were (moved with a form or a terminal's lines), and what the
//   typings drew wherever it was found (an echo scrolled up), the field gone too. It takes the
//   place of the last one and of the fields typed before it, until the next.
// - A stream from a time carries, before its `Epoch`, the last `secret_blanks` and the
//   `secret_typed` of each field typed since and still blanked there, so a seek greys them from
//   its start.
// - A seek's places greyed are those at its target, as the pointer is (follower.ts).
// - At most `MAX_FIELDS` typed fields at once (one more ends the oldest), and a `secret_blanks`'
//   first `MAX_SHOWN` places.

import type { RecordEntry } from '../records.ts';
import { Follower, eventOf } from './follower.ts';

/** The edge's blank colour (salsa frame's `BLANK_RGB`). */
export const BLANK_COLOR = '#404040';
/** The most fields blanked at once (crates/salsa-rec's `MAX_FIELDS`). */
export const MAX_FIELDS = 64;
/** The most places of a `secret_blanks` taken (crates/salsa-rec's `MAX_SHOWN`). */
export const MAX_SHOWN = MAX_FIELDS * 18;

/** A field, in screen pixels. */
export interface Field {
  x: number;
  y: number;
  width: number;
  height: number;
}

const isPixel = (v: unknown): v is number => typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= 0xffff;

/** A `region` member: four integers that fit the screen's pixels, the size at least one. */
function fieldOf(v: unknown): Field | null {
  if (typeof v !== 'object' || v === null) return null;
  const { x, y, width, height } = v as Record<string, unknown>;
  if (!isPixel(x) || !isPixel(y) || !isPixel(width) || !isPixel(height) || width === 0 || height === 0) return null;
  return { x, y, width, height };
}

const same = (a: Field, b: Field): boolean => a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;

/** The places greyed at a point in a recording: the last screen's, then the fields typed since,
 * oldest first. */
export class Blanked extends Follower {
  #shown: Field[] = [];
  #typed: Field[] = [];

  /** The places greyed now. */
  get fields(): readonly Field[] {
    return this.#typed.length === 0 ? this.#shown : [...this.#shown, ...this.#typed];
  }

  take(r: RecordEntry): boolean {
    const v = eventOf(r);
    if (v === null) return false;
    const { event } = v;
    if (event === 'secret_blanks') {
      const places = (l: unknown): Field[] => (Array.isArray(l) ? l.map(fieldOf).filter((f): f is Field => f !== null) : []);
      const shown = [...places(v['fields']), ...places(v['inks'])].slice(0, MAX_SHOWN);
      const before = this.fields;
      this.#shown = shown;
      this.#typed = [];
      return shown.length !== before.length || shown.some((f, i) => !same(f, before[i]!));
    }
    const field = fieldOf(v['region']);
    if (field === null) return false;
    if (event === 'secret_typed' && !this.#typed.some((f) => same(f, field))) {
      if (this.#typed.length === MAX_FIELDS) this.#typed.shift();
      this.#typed.push(field);
      return true;
    }
    if (event === 'secret_field_gone') {
      const before = this.#typed.length;
      this.#typed = this.#typed.filter((f) => !same(f, field));
      return this.#typed.length !== before;
    }
    return false;
  }

  protected reset(): void {
    this.#shown = [];
    this.#typed = [];
  }
}

/** Paints `fields` on `canvas`, a `width` × `height` desktop's overlay, the rest clear. */
export function paintBlanks(canvas: HTMLCanvasElement, fields: readonly Field[], width: number, height: number): void {
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
  const g = canvas.getContext('2d');
  if (g === null) return;
  g.clearRect(0, 0, width, height);
  g.fillStyle = BLANK_COLOR;
  for (const f of fields) g.fillRect(f.x, f.y, f.width, f.height);
}
