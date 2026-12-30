import assert from 'node:assert/strict';
import test from 'node:test';

import { coversOf, typingOf } from './cover.ts';
import type { Box, Pixels } from './hidden.ts';

const [W, H] = [260, 120];
const GLYPHS: Readonly<Record<string, readonly string[]>> = {
  '7': ['######', '.....#', '....#.', '....#.', '...#..', '...#..', '..#...', '..#...'],
  '3': ['.####.', '#....#', '.....#', '..###.', '.....#', '.....#', '#....#', '.####.'],
  '9': ['.####.', '#....#', '#....#', '.#####', '.....#', '.....#', '#...#.', '.###..'],
  '4': ['....#.', '...##.', '..#.#.', '.#..#.', '#...#.', '######', '....#.', '....#.'],
  '1': ['..##..', '.#.#..', '...#..', '...#..', '...#..', '...#..', '...#..', '.#####'],
  '*': ['......', '.####.', '######', '######', '######', '######', '.####.', '......'],
};

/** A page of `words`, each from its x and y, `ink` on `ground`; `label` marks what stands around a field. */
function page(words: readonly (readonly [string, number, number])[], ink = [20, 20, 30], ground = [255, 255, 255], label = true): Pixels {
  const rgb = new Uint8Array(W * H * 3);
  for (let p = 0; p < W * H; p++) rgb.set(ground, p * 3);
  const put = (x: number, y: number) => rgb.set(ink, (y * W + x) * 3);
  // A field's frame, and its label over it.
  if (label) {
    for (let x = 14; x < 130; x++) for (const y of [34, 52]) put(x, y);
    for (let y = 34; y <= 52; y++) for (const x of [14, 130]) put(x, y);
    for (let x = 14; x < 60; x++) if (x % 5 !== 0) for (let y = 20; y < 27; y++) put(x, y);
  }
  for (const [text, x, y] of words) [...text].forEach((c, k) => GLYPHS[c]!.forEach((row, j) => [...row].forEach((on, i) => on === '#' && put(x + k * 8 + i, y + j))));
  return { width: W, height: H, rgb };
}

const CODE = '739413';
const empty = page([]);
const typed = page([[CODE, 20, 40]]);
const covers = (shot: Pixels, later = true, after = typed, n = CODE.length) => coversOf([typingOf(empty, after, n)], shot, () => later)[0]!;
/** Whether every pixel of `word` at x, y is under a box. */
const hides = (boxes: readonly Box[], word: string, x: number, y: number) =>
  [...word].every((_, k) => [x + k * 8, x + k * 8 + 5].every((i) => [y, y + 7].every((j) => boxes.some((b) => b.left <= i && i <= b.right && b.top <= j && j <= b.bottom))));

test('a value is covered in its field, and wherever the same letters show again', () => {
  assert.ok(hides(covers(typed), CODE, 20, 40));
  // The page scrolled, and says it again below.
  const again = page([[CODE, 21, 13], [CODE, 150, 90]], undefined, undefined, false);
  assert.ok(hides(covers(again), CODE, 21, 13) && hides(covers(again), CODE, 150, 90));
  // It was on the screen before it was typed, and in other colours.
  assert.ok(hides(covers(page([[CODE, 90, 80]], [240, 240, 240], [30, 40, 90]), false), CODE, 90, 80));
  // A part of it is covered with the word it stands in.
  assert.ok(hides(covers(page([[`11${CODE}`, 60, 80]])), `11${CODE}`, 60, 80));
});

test('what a field shows once its page is as it was is covered with it, and nothing on another page', () => {
  // Dots, then the value once it is shown: its letters were never seen.
  const dots = page([['******', 20, 40]]);
  assert.ok(hides(covers(page([[CODE, 20, 40]]), true, dots), CODE, 20, 40));
  // Not before it was typed in, nor in a page with nothing of it around.
  assert.deepEqual(covers(page([['44', 20, 40]]), false), []);
  assert.deepEqual(covers(page([['441', 20, 40]], undefined, undefined, false)), []);
});

test('a value of one or two letters is covered in its field alone', () => {
  const two = page([['73', 20, 40]]);
  const shot = page([['73', 20, 40], ['73', 150, 90]]);
  assert.ok(hides(covers(shot, true, two, 2), '73', 20, 40));
  assert.ok(!hides(covers(shot, true, two, 2), '73', 150, 90));
});

test('a screen of another size has no field of it', () => {
  assert.deepEqual(coversOf([typingOf({ width: 1, height: 1, rgb: new Uint8Array(3) }, typed, 6)], typed, () => true), [[]]);
});
