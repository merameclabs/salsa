// Whether what a person typed while they taught a skill was hidden by the screen: a password's
// field shows a row of the same mark, one a character, and a terminal's prompt shows nothing at
// all. The desktop is pixels, so its pixels are what says so; the app marks a value found hidden a
// secret (its teach.tsx), which the person can undo, and never sends it. Pure: it reads two pictures.
//
// **It fails to the safe side.** Typing is hidden unless the picture shows writing about as long as
// what was typed: a picture blurred by a lossy codec, one that isn't there yet, or a short code's
// two or three dots are then a secret the person may untick, not one that is sent. One star looks
// like a letter, but not like a digit: it is told apart where the one character typed was a digit.

/** A picture's pixels, RGB, rows top to bottom. */
export interface Pixels {
  readonly width: number;
  readonly height: number;
  readonly rgb: Uint8Array;
}

/** How far a channel is from another to be another colour: more than a lossy codec's noise. */
export const APART = 48;
/** How much of its box a mark fills, at least: a round dot is 78 % of it, and a small one, smoothed, less. */
const SOLID = 0.6;
/** How much of their box a row of dots that touch fills, at least: more than any letters do. */
const DOTS = 0.76;

/** How far pixel `i` of `a` is from pixel `j` of `b`: its channel that is furthest. */
export function apart(a: Uint8Array, i: number, b: Uint8Array, j: number): number {
  return Math.max(Math.abs(a[i]! - b[j]!), Math.abs(a[i + 1]! - b[j + 1]!), Math.abs(a[i + 2]! - b[j + 2]!));
}

export interface Box {
  readonly left: number;
  readonly right: number;
  readonly top: number;
  readonly bottom: number;
}

/** The runs of `true` among `n`, those at most `gap` apart as one. */
export function runs(n: number, on: (i: number) => boolean, gap: number): (readonly [number, number])[] {
  const out: [number, number][] = [];
  for (let i = 0; i < n; i++) {
    if (!on(i)) continue;
    const last = out.at(-1);
    if (last !== undefined && i - last[1] <= gap + 1) last[1] = i;
    else out.push([i, i]);
  }
  return out;
}

/** Where `after` differs from `before`: a box for each line of it, and for each part of a line
 * that stands well apart from the next (a clock beside a field). */
export function changes(before: Pixels, after: Pixels): Box[] {
  const { width, height } = after;
  const changed = new Uint8Array(width * height);
  const rows = new Uint8Array(height);
  for (let p = 0; p < changed.length; p++) {
    if (apart(before.rgb, p * 3, after.rgb, p * 3) <= APART) continue;
    changed[p] = 1;
    rows[(p / width) | 0] = 1;
  }
  return runs(height, (y) => rows[y] === 1, 2).flatMap(([top, bottom]) => {
    const columns = new Uint8Array(width);
    for (let y = top; y <= bottom; y++) for (let x = 0; x < width; x++) columns[x]! |= changed[y * width + x]!;
    return runs(width, (x) => columns[x] === 1, 2 * (bottom - top + 1)).map(([left, right]) => ({ left, right, top, bottom }));
  });
}

/** The commonest colour of the box and a little around it (small dots fill most of theirs), as
 * where in the picture a pixel of it is. */
export function groundOf({ rgb, width, height }: Pixels, box: Box): number {
  const seen = new Map<number, { n: number; i: number }>();
  for (let y = Math.max(0, box.top - 4); y <= Math.min(height - 1, box.bottom + 4); y++) {
    for (let x = box.left; x <= box.right; x++) {
      const i = (y * width + x) * 3;
      const key = ((rgb[i]! >> 4) << 8) | ((rgb[i + 1]! >> 4) << 4) | (rgb[i + 2]! >> 4);
      const was = seen.get(key);
      if (was === undefined) seen.set(key, { n: 1, i });
      else was.n++;
    }
  }
  return [...seen.values()].reduce((a, b) => (b.n > a.n ? b : a)).i;
}

/** A shape of a line: columns of ink with none beside them, and the box its ink fills. */
interface Shape extends Box {
  /** A filled mark, or several that touch: most of its box is ink, with no gap in a row or a column
   * of it, or nearly all is. A letter or a digit has an arm, a hole or a gap. */
  readonly solid: boolean;
}

export type Ink = (x: number, y: number) => boolean;

/** The highest line looked at: a page that came or went whole is no typing. */
export const HIGHEST = 120;
/** How much of the strongest's difference from the ground is ink: smoothed dots touch at the
 * first, and their blurred ones fall apart at the last. */
export const INKS = [0.5, 0.7];

/** The box's ink, `share` of the strongest or more, without a frame around it, an underline, the text's caret or a terminal's block. */
export function inkOf(after: Pixels, box: Box, share: number): Ink {
  const { left, right, top, bottom } = box;
  const [w, h] = [right - left + 1, bottom - top + 1];
  const ground = groundOf(after, box);
  const depths = new Uint8Array(w * h);
  let strongest = 0;
  for (let i = 0; i < depths.length; i++) {
    depths[i] = apart(after.rgb, ((top + ((i / w) | 0)) * after.width + left + (i % w)) * 3, after.rgb, ground);
    strongest = Math.max(strongest, depths[i]!);
  }
  const least = Math.max(APART, strongest * share);
  const on: Ink = (x, y) => x >= left && x <= right && y >= top && y <= bottom && depths[(y - top) * w + x - left]! > least;
  const count = (n: number, at: (i: number) => boolean) => Array.from({ length: n }, (_, i) => +at(i)).reduce((a, b) => a + b, 0);
  const rows = new Set(Array.from({ length: h }, (_, i) => top + i).filter((y) => w > h && count(w, (i) => on(left + i, y)) > 0.8 * w));
  const text: Ink = (x, y) => !rows.has(y) && on(x, y);
  // As high as the box, where all the rest is lower.
  const high = new Set(Array.from({ length: w }, (_, i) => left + i).filter((x) => count(h, (i) => text(x, top + i)) >= 0.8 * h));
  const rest = runs(h, (i) => count(w, (k) => !high.has(left + k) && text(left + k, top + i)) > 0, h)[0];
  return rest !== undefined && rest[1] - rest[0] + 1 > 0.85 * h ? text : (x, y) => !high.has(x) && text(x, y);
}

/** The shapes in `box`, left to right. */
export function shapesOf(box: Box, inked: Ink): Shape[] {
  const [w, h] = [box.right - box.left + 1, box.bottom - box.top + 1];
  const across = (y: number, from: number, to: number) => runs(to - from + 1, (i) => inked(from + i, y), 0);
  const down = (x: number, from: number, to: number) => runs(to - from + 1, (i) => inked(x, from + i), 0);
  return runs(w, (i) => down(box.left + i, box.top, box.bottom).length > 0, 0).map(([from, to]): Shape => {
    const [left, right] = [box.left + from, box.left + to];
    const own = runs(h, (i) => across(box.top + i, left, right).length > 0, h)[0]!;
    const [top, bottom] = [box.top + own[0], box.top + own[1]];
    const rows = Array.from({ length: bottom - top + 1 }, (_, i) => across(top + i, left, right));
    const columns = Array.from({ length: right - left + 1 }, (_, i) => down(left + i, top, bottom));
    const ink = rows.flat().reduce((n, [a, b]) => n + b - a + 1, 0);
    const fill = ink / (rows.length * columns.length);
    return { left, right, top, bottom, solid: fill >= DOTS || (fill >= SOLID && [...rows, ...columns].every((r) => r.length <= 1)) };
  });
}

/** Whether the shapes are one and the same mark over and over, evenly apart. */
function alike(shapes: readonly Shape[], inked: Ink): boolean {
  const first = shapes[0]!;
  if (shapes.length < 2) return false;
  const pitch = (shapes.at(-1)!.left - first.left) / (shapes.length - 1);
  return shapes.every((s, k) => {
    if (Math.abs(s.left - first.left - k * pitch) > 1.5 || Math.abs(s.right - s.left - first.right + first.left) > 1) return false;
    if (Math.abs(s.top - first.top) > 1 || Math.abs(s.bottom - first.bottom) > 1) return false;
    let [same, all] = [0, 0];
    for (let y = first.top; y <= first.bottom; y++) {
      for (let x = 0; x <= first.right - first.left; x++) {
        const [a, b] = [inked(first.left + x, y), inked(s.left + x, y)];
        all += +(a || b);
        same += +(a && b);
      }
    }
    return same >= 0.7 * all;
  });
}

/** The shapes without the two ends of a field's frame around them, where its round corners left
 * them: each as high as the box, with all between them well inside it. As letters, they would make
 * what was typed as long as the field. */
function unframed(shapes: readonly Shape[], box: Box): readonly Shape[] {
  const [first, last, inside] = [shapes[0], shapes.at(-1), shapes.slice(1, -1)];
  const side = (s: Shape) => s.bottom - s.top >= 0.8 * (box.bottom - box.top);
  if (inside.length === 0 || !side(first!) || !side(last!)) return shapes;
  return inside.every((s) => s.top >= Math.max(first!.top, last!.top) + 2 && s.bottom <= Math.min(first!.bottom, last!.bottom) - 2) ? inside : shapes;
}

/** The marks alone, where the line is the same mark three times or more beside higher shapes: a
 * prompt's bars (`|****|`), or what `inkOf` left of them, which would make a line of it that isn't
 * all alike. Two marks are left as they are, as `book` has them. */
function unbarred(shapes: readonly Shape[], inked: Ink): readonly Shape[] {
  const middle = shapes[shapes.length >> 1]!;
  const low = (s: Shape) => s.bottom - s.top <= 1.2 * (middle.bottom - middle.top);
  const inside = shapes.slice(shapes.findIndex(low), shapes.findLastIndex(low) + 1);
  return inside.length >= 3 && inside.length < shapes.length && alike(inside, inked) ? inside : shapes;
}

/** How high the shapes' line is. */
function highOf(shapes: readonly Shape[]): number {
  return Math.max(...shapes.map((s) => s.bottom)) - Math.min(...shapes.map((s) => s.top)) + 1;
}

/** What changed in a box, of `typed` characters typed (`digit`: one, a digit): `marks`, a row of marks for them; `writing`,
 * about as long as them; or neither. */
export function madeOf(before: Pixels, after: Pixels, box: Box, share: number, typed: number, digit = false): 'marks' | 'writing' | null {
  const inked = inkOf(after, box, share);
  const all = unframed(shapesOf(box, inked), box);
  if (all.length === 0) return null;
  const shapes = unbarred(all, inked);
  const high = highOf(shapes);
  const width = (some: readonly Shape[]) => some.reduce((n, s) => n + s.right - s.left + 1, 0);
  const same = alike(shapes, inked);
  if (same || width(shapes.filter((s) => !s.solid)) < width(shapes) / 2) {
    // The last may not be drawn yet; one mark alone may be anything. Marks that aren't alike are a
    // row only as near each other as a line's parts are (`changes`): the edge of a list that opened
    // over a page is one line too, with the slivers of the page's own words along it.
    const wide = 2 * (box.bottom - box.top + 1);
    const rows = shapes.reduce<Shape[][]>((all, s) => {
      const row = all.at(-1);
      if (row === undefined || (!same && s.left - row.at(-1)!.right > wide)) all.push([s]);
      else row.push(s);
      return all;
    }, []);
    return high > 2 && rows.some((row) => row.length > 1 && row.length <= typed && row.length >= typed * 0.6) ? 'marks' : null;
  }
  // A digit is higher than it is wide, and a star isn't. One mark alone says no more than that.
  if (digit && shapes.every((s) => s.solid || s.bottom - s.top + 1 < 1.2 * (s.right - s.left + 1))) return 'marks';
  const [left, right] = [shapes[0]!.left, shapes.at(-1)!.right];
  const each = (right - left + 1) / typed / high;
  if (high < 5 || each <= 0.15 || each >= 1.5) return null;
  // Writing in the very place of other writing is a clock's, or a count's: what is typed begins on
  // nothing, or on what it replaces: words marked, or a hint of another length.
  const was = shapesOf(box, inkOf(before, box, share));
  const there = was.length > 0 && Math.abs(was[0]!.left - left) < high / 2 && Math.abs(was.at(-1)!.right - right) < high / 2;
  return there && apart(before.rgb, groundOf(before, box), after.rgb, groundOf(after, box)) <= APART ? null : 'writing';
}

/** Whether the screen hid the `typed` characters (`digit`: one, a digit) typed between `before` and `after`: true unless
 * `after` shows them, as writing that wasn't there, and no row of marks beside it. So one letter that
 * chose an entry of a list (`Y`) counts as hidden, and its step comes ticked Secret: a list shows its
 * entry, not what was typed, and one letter alone in its box can be a password's ("the 2nd and 5th
 * letters of your password"). The person unticks it. */
export function hidTyping(before: Pixels, after: Pixels, typed: number, digit = false): boolean {
  if (before.width !== after.width || before.height !== after.height) return true;
  const lines = changes(before, after).filter((box) => box.bottom - box.top < HIGHEST);
  const made = lines.map((box) => INKS.map((share) => madeOf(before, after, box, share, typed, digit)));
  return made.some((m) => m.includes('marks')) || !made.some((m) => m.every((x) => x === 'writing'));
}
