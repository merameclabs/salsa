// Where the screens of a demonstration show a value its person marked a secret, so that the app
// covers it before a screen is sent (its teach.tsx). Two ways, for each typing:
//
// - **Its field**: where the typing changed the screen, out to the field's edge, on each later
//   screen that has the same things around it. What the field shows there by then (dots, the value
//   once an eye was pressed) is covered with it.
// - **Its letters**: the same letters in the same size, anywhere on any screen, before it was typed
//   too: a page that scrolled, a terminal's line further up. A few of them together are enough (the
//   key in the command that set it), and the word they stand in goes with them, for the last letters
//   may not have been drawn yet when the screen was read.
//
// **It doesn't find all.** The same value in another size or font isn't found, nor are the letters
// of one or two looked for, which are everywhere. Measured on pages and terminals it wasn't tuned
// on, with a model reading the covered screens: of 52 browser screens that showed the value, 8 still
// did (a heading, code, the address bar), and of 90 terminal screens none. So the app shows the
// person the screens as they are sent, and the guide says so.
// Pure: it reads pictures.

import { APART, type Box, HIGHEST, INKS, type Pixels, apart, changes, groundOf, inkOf, madeOf, shapesOf } from './hidden.ts';

/** The fewest letters whose picture is looked for elsewhere, and how many of a longer value's are
 * looked for together: a part of it is found too (a key in the command that set it). */
const FEWEST = 3;
const TOGETHER = 5;
/** How alike (1: the same) a letter is to be to the value's, and all of them on average: a browser
 * draws the same letter a part of a pixel further, and a lossy codec blurs it. */
const LIKE = 0.8;
const ALL_LIKE = 0.9;

/** A picture's brightness, a byte a pixel, each blurred with those beside it. */
interface Plane {
  readonly width: number;
  readonly height: number;
  readonly at: Uint8Array;
  /** As it is, not blurred. */
  readonly grey: Uint8Array;
}

/** A letter (or a few that touch) of what was typed: how much of each pixel is ink, 0 to 1. */
interface Letter {
  readonly width: number;
  readonly height: number;
  readonly ink: Float32Array;
  /** The root of its ink's squares. */
  readonly norm: number;
  /** Where its ink is strongest; then a few places that are ink, and a few that are clear. */
  readonly core: number;
  readonly on: readonly number[];
  readonly off: readonly number[];
  /** A bar, a dot or a dash: found on any screen. */
  readonly plain: boolean;
  /** Where it is from the one before it. */
  readonly dx: number;
  readonly dy: number;
}

/** What a line of the typing shows, letter by letter. */
interface Line {
  readonly letters: readonly Letter[];
  /** The widest gap within a word of it. */
  readonly gap: number;
}

/** A field: its box, and what is around it, to know it again by: which pixels there aren't its
 * `ground` (from the left top of `around`), less those by its edge, which the focus colours. */
interface Field {
  readonly box: Box;
  readonly around: Box;
  readonly ground: Uint8Array;
  readonly ink: Uint8Array;
}

/** What a typing left on the screen, of `width` × `height`. */
export interface Typing {
  readonly width: number;
  readonly height: number;
  readonly fields: readonly Field[];
  readonly lines: readonly Line[];
}

function planeOf({ width, height, rgb }: Pixels): Plane {
  const grey = new Uint8Array(width * height);
  for (let p = 0; p < grey.length; p++) grey[p] = (rgb[p * 3]! + 2 * rgb[p * 3 + 1]! + rgb[p * 3 + 2]!) >> 2;
  const at = new Uint8Array(grey);
  for (let p = 1; p < grey.length - 1; p++) at[p] = (grey[p - 1]! + 2 * grey[p]! + grey[p + 1]! + 2) >> 2;
  return { width, height, at, grey };
}

/** The letters in `box`, or null: too few to look for. */
function lineOf(after: Pixels, plane: Plane, box: Box): Line | null {
  // One on each side of a letter is its blur.
  const shapes = shapesOf(box, inkOf(after, box, INKS[0]!)).filter((s) => s.left > 0 && s.right < after.width - 1);
  if (shapes.length < FEWEST) return null;
  const ground = plane.grey[groundOf(after, box) / 3]!;
  const high = Math.max(...shapes.map((s) => s.bottom - s.top + 1));
  const letters = shapes.map((s, k): Letter => {
    const [width, height] = [s.right - s.left + 3, s.bottom - s.top + 1];
    const ink = Float32Array.from({ length: width * height }, (_, i) => Math.abs(plane.at[(s.top + ((i / width) | 0)) * after.width + s.left - 1 + (i % width)]! - ground));
    const most = Math.max(...ink);
    for (let i = 0; i < ink.length; i++) ink[i]! /= most;
    const last = shapes[k - 1] ?? s;
    const some = (is: (ink: number) => boolean) => {
      const all = [...ink.keys()].filter((i) => is(ink[i]!));
      return [1, 3, 5].map((n) => all[Math.floor((all.length * n) / 6)] ?? 0);
    };
    return { width, height, ink, norm: Math.hypot(...ink), core: ink.indexOf(1), on: some((i) => i > 0.8), off: some((i) => i < 0.05), plain: s.solid, dx: s.left - last.left, dy: s.top - last.top };
  });
  return { letters, gap: Math.max(Math.ceil(high * 0.3), ...shapes.slice(1).map((s, k) => s.left - shapes[k]!.right).filter((g) => g < high * 0.55)) };
}

/** `box`, out over its ground to what bounds the field: at most `x` pixels to a side and `y` up and down. */
function fieldOf(p: Pixels, box: Box, x: number, y: number): Box {
  const ground = groundOf(p, box);
  let { left, right, top, bottom } = box;
  const clear = (x0: number, x1: number, y0: number, y1: number) => {
    for (let j = y0; j <= y1; j++) for (let i = x0; i <= x1; i++) if (apart(p.rgb, (j * p.width + i) * 3, p.rgb, ground) > APART) return false;
    return true;
  };
  while (top > Math.max(0, box.top - y) && clear(left, right, top - 1, top - 1)) top--;
  while (bottom < Math.min(p.height - 1, box.bottom + y) && clear(left, right, bottom + 1, bottom + 1)) bottom++;
  while (left > Math.max(0, box.left - x) && clear(left - 1, left - 1, box.top, box.bottom)) left--;
  while (right < Math.min(p.width - 1, box.right + x) && clear(right + 1, right + 1, box.top, box.bottom)) right++;
  return { left, right, top, bottom };
}

/** What isn't `ground` in `around` a field's `box`, a byte a pixel; none by the field's edge. */
function inkAround(p: Pixels, { box, around, ground }: Pick<Field, 'box' | 'around' | 'ground'>): Uint8Array {
  const across = around.right - around.left + 1;
  const out = new Uint8Array(across * (around.bottom - around.top + 1));
  for (let i = 0; i < out.length; i++) {
    const [x, y] = [around.left + (i % across), around.top + ((i / across) | 0)];
    if (y >= box.top - 5 && y <= box.bottom + 5 && x >= box.left - 5 && x <= box.right + 5) continue;
    out[i] = +(apart(p.rgb, (y * p.width + x) * 3, ground, 0) > APART);
  }
  return out;
}

/** What the `typed` characters typed between `before` and `after` left on the screen. */
export function typingOf(before: Pixels, after: Pixels, typed: number): Typing {
  const { width, height } = after;
  if (before.width !== width || before.height !== height) return { width, height, fields: [], lines: [] };
  const lines = changes(before, after).filter((box) => box.bottom - box.top < HIGHEST);
  const made = lines.filter((box) => INKS.some((share) => madeOf(before, after, box, share, typed) !== null));
  // Where nothing is surely the typing, all that changed may be.
  const boxes = made.length > 0 ? made : lines;
  const plane = planeOf(after);
  return {
    width,
    height,
    fields: boxes.map((line) => {
      const high = line.bottom - line.top + 1;
      const box = fieldOf(after, line, 40 * high, Math.ceil(high * 0.6));
      const around = { left: Math.max(0, box.left - 4 * high), right: Math.min(width - 1, box.right + 4 * high), top: Math.max(0, box.top - 3 * high), bottom: Math.min(height - 1, box.bottom + 3 * high) };
      const at = groundOf(after, around);
      const field = { box, around, ground: after.rgb.slice(at, at + 3) };
      return { ...field, ink: inkAround(after, field) };
    }),
    // A row of marks tells nothing of the value, and stands on other screens too.
    lines: boxes.flatMap((box) => (INKS.every((share) => madeOf(before, after, box, share, typed) === 'marks') ? [] : (lineOf(after, plane, box) ?? []))),
  };
}

/** Whether `shot` has around the field what was there as it was typed in: most of what isn't bare ground. */
function sameAround(field: Field, shot: Pixels): boolean {
  const now = inkAround(shot, field);
  let [same, all] = [0, 0];
  for (let i = 0; i < now.length; i++) {
    all += now[i]! | field.ink[i]!;
    same += now[i]! & field.ink[i]!;
  }
  return all > 0 && same >= 0.75 * all;
}

/** How alike the letter with its left top at (x, y) is to `letter`, on that `ground`: 0 to 1. */
function likeness({ at, width: across, height: down }: Plane, letter: Letter, x: number, y: number, ground: number): number {
  const { width, height, ink } = letter;
  if (x < 0 || y < 0 || x + width > across || y + height > down) return 0;
  // Most places are told by a few of their pixels.
  const depthAt = (i: number) => Math.abs(at[(y + ((i / width) | 0)) * across + x + (i % width)]! - ground);
  const depth = depthAt(letter.core);
  if (depth < APART || letter.on.some((i) => depthAt(i) < depth * 0.45) || letter.off.some((i) => depthAt(i) > depth * 0.45)) return 0;
  let [both, own] = [0, 0];
  for (let j = 0, i = 0; j < height; j++) {
    for (let p = (y + j) * across + x, end = p + width; p < end; p++, i++) {
      const depth = Math.abs(at[p]! - ground);
      both += depth * ink[i]!;
      own += depth * depth;
    }
  }
  return own === 0 ? 0 : both / (Math.sqrt(own) * letter.norm);
}

/** Where `shot` shows a few letters of the line that stand together: each place, with the word around it. */
function placesOf({ letters, gap }: Line, shot: Plane): Box[] {
  const { at, grey, width } = shot;
  const out: Box[] = [];
  for (let k = 0; k + FEWEST <= letters.length && (k === 0 || k + TOGETHER <= letters.length + 1); k += 2) {
    const some = letters.slice(k, k + TOGETHER);
    if (some.filter((l) => !l.plain).length < FEWEST) continue;
    const first = some[0]!;
    const core = ((first.core / first.width) | 0) * width + (first.core % first.width);
    // How far the rest stand above and below the first.
    let [above, below, dy] = [0, 0, 0];
    for (const l of some) {
      if (l !== first) dy += l.dy;
      above = Math.min(above, dy);
      below = Math.max(below, dy + l.height - first.height);
    }
    for (let y = 0; y + first.height <= shot.height; y++) {
      for (let x = 0; x + first.width <= width; x++) {
        // No letter has ink left of it.
        const from = y * width + x;
        const ground = grey[from]!;
        if (Math.abs(at[from + core]! - ground) < APART) continue;
        let sum = likeness(shot, first, x, y, ground);
        if (sum < LIKE) continue;
        let [left, top] = [x, y];
        let n = 1;
        for (; n < some.length; n++) {
          const next = some[n]!;
          let best = 0;
          let shift = 0;
          for (const d of [0, -1, 1]) {
            const like = likeness(shot, next, left + next.dx + d, top + next.dy, ground);
            if (like > best) [best, shift] = [like, d];
          }
          if (best < LIKE) break;
          sum += best;
          left += next.dx + shift;
          top += next.dy;
        }
        if (n < some.length || sum < ALL_LIKE * n) continue;
        out.push(wordAt(shot, x + 1, left + some.at(-1)!.width - 2, Math.max(0, y + above), Math.min(shot.height, y + first.height + below) - 1, ground, gap));
      }
    }
  }
  return out;
}

/** The word on `ground` that has ink from `left` to `right`, and a little around it. */
function wordAt({ at, width, height }: Plane, left: number, right: number, top: number, bottom: number, ground: number, gap: number): Box {
  const blank = (x: number) => {
    for (let y = top; y <= bottom; y++) if (Math.abs(at[y * width + x]! - ground) > APART) return false;
    return true;
  };
  // No further than a long value goes.
  const [first, last] = [Math.max(0, left - 30 * (bottom - top)), Math.min(width - 1, right + 30 * (bottom - top))];
  for (let i = 1; i <= gap && left - i >= first; i++) if (!blank(left - i)) [left, i] = [left - i, 0];
  for (let i = 1; i <= gap && right + i <= last; i++) if (!blank(right + i)) [right, i] = [right + i, 0];
  return { left: Math.max(0, left - 2), right: Math.min(width - 1, right + 2), top: Math.max(0, top - 4), bottom: Math.min(height - 1, bottom + 4) };
}

/** Where `shot` shows what was typed, each of `typings`; `later`, whether it was taken once it was. */
export function coversOf(typings: readonly Typing[], shot: Pixels, later: (typing: number) => boolean): Box[][] {
  const plane = planeOf(shot);
  return typings.map((typing, i) => {
    const boxes = [
      ...(later(i) && typing.width === shot.width && typing.height === shot.height ? typing.fields.filter((f) => sameAround(f, shot)).map((f) => f.box) : []),
      ...typing.lines.flatMap((line) => placesOf(line, plane)),
    ];
    // The parts of one word have a box each, over one another: one for them all.
    const out: Box[] = [];
    for (let b of boxes.sort((a, z) => a.left - z.left)) {
      for (let k = out.length - 1; k >= 0; k--) {
        const o = out[k]!;
        const [top, bottom] = [Math.min(o.top, b.top), Math.max(o.bottom, b.bottom)];
        if (b.left > o.right || bottom - top > 1.3 * Math.min(o.bottom - o.top, b.bottom - b.top)) continue;
        b = { left: Math.min(o.left, b.left), right: Math.max(o.right, b.right), top, bottom };
        out.splice(k, 1);
      }
      out.push(b);
    }
    return out;
  });
}
