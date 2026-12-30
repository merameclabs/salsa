import assert from 'node:assert/strict';
import test from 'node:test';

import { type Pixels, hidTyping } from './hidden.ts';

const [W, H] = [200, 60];

/** A white field with `marks` drawn from (20, 20), each a list of rows of `#`, `pitch` apart, and a
 * caret after them. */
function field(marks: readonly (readonly string[])[], pitch: number, caret = true): Pixels {
  const data = new Uint8Array(W * H * 3).fill(255);
  const ink = (x: number, y: number) => data.set([20, 20, 30], (y * W + x) * 3);
  marks.forEach((rows, k) => rows.forEach((row, y) => [...row].forEach((c, x) => c === '#' && ink(20 + k * pitch + x, 20 + y))));
  if (caret) for (let y = 14; y < 32; y++) ink(20 + marks.length * pitch + 1, y);
  return { width: W, height: H, rgb: data };
}

const DOT = ['.###.', '#####', '#####', '#####', '.###.'];
const RING = ['.###.', '#...#', '#...#', '#...#', '.###.'];
const STAR = ['#.#.#', '.###.', '#####', '.###.', '#.#.#'];
const SEVEN = ['######', '.....#', '....#.', '....#.', '...#..', '...#..', '..#...', '..#...'];
const FOUR = ['....#.', '...##.', '..#.#.', '.#..#.', '#...#.', '######', '....#.', '....#.'];
// "limit", as wide as its letters are.
const LETTERS = [
  ['#', '#', '#', '#', '#', '#', '#'],
  ['#', '.', '#', '#', '#', '#', '#'],
  ['.......', '.......', '#######', '#..#..#', '#..#..#', '#..#..#', '#..#..#'],
  ['#', '.', '#', '#', '#', '#', '#'],
  ['.#.', '.#.', '###', '.#.', '.#.', '.#.', '.##'],
];

test('a row of the same mark, one a character, is typing the screen hid', () => {
  const empty = field([], 9);
  assert.equal(hidTyping(empty, field(Array(10).fill(DOT), 9), 10), true);
  // The last characters aren't drawn yet, or the caret isn't shown just then.
  assert.equal(hidTyping(empty, field(Array(8).fill(DOT), 9), 10), true);
  assert.equal(hidTyping(empty, field(Array(10).fill(DOT), 9, false), 10), true);
  // The field said "Password" until then.
  assert.equal(hidTyping(field(LETTERS, 9, false), field(Array(10).fill(DOT), 9), 10), true);
});

test('text the screen shows is not hidden', () => {
  assert.equal(hidTyping(field([], 9), field(LETTERS, 9), 5), false);
  // One digit, two and three: a quantity, a floor.
  for (const n of [1, 2, 3]) assert.equal(hidTyping(field([], 9), field([SEVEN, FOUR, SEVEN].slice(0, n), 9), n), false, `${n}`);
  // In the place of a longer hint.
  assert.equal(hidTyping(field(Array(9).fill(FOUR), 9, false), field([SEVEN, FOUR, SEVEN], 9), 3), false);
  // The field got its frame (the focus) with the text.
  const framed = field(LETTERS, 9);
  for (let x = 12; x < 90; x++) for (const y of [12, 13, 34, 35]) framed.rgb.set([20, 60, 200], (y * W + x) * 3);
  assert.equal(hidTyping(field([], 9), framed, 5), false);
});

test("the round ends of a field's frame are no letters, and a row of marks in one is still hidden", () => {
  // A frame as wide as a page's field: its straight sides are ink, its corners are not.
  const [w, h] = [900, 60];
  const framed = (inside: Pixels | null) => {
    const rgb = new Uint8Array(w * h * 3).fill(255);
    if (inside !== null) for (let y = 16; y < 32; y++) for (let x = 0; x < W; x++) rgb.set(inside.rgb.subarray((y * W + x) * 3, (y * W + x) * 3 + 3), (y * w + x) * 3);
    if (inside !== null) for (let y = 8; y < 40; y++) for (const [x, top, bottom] of [[10, 12, 35], [11, 10, 33], [12, 14, 37], [887, 14, 37], [888, 10, 33], [889, 12, 35]] as const) if (y >= top && y <= bottom) rgb.set([20, 60, 200], (y * w + x) * 3);
    if (inside !== null) for (let x = 14; x < 886; x++) for (const y of [8, 9, 38, 39]) rgb.set([20, 60, 200], (y * w + x) * 3);
    return { width: w, height: h, rgb };
  };
  assert.equal(hidTyping(framed(null), framed(field(LETTERS, 9)), 5), false);
  assert.equal(hidTyping(framed(null), framed(field(Array(8).fill(DOT), 9)), 8), true);
  assert.equal(hidTyping(framed(null), framed(field([], 9)), 8), true);
});

test('marks between two tall ones are hidden, whether the tall ones were typed or are the prompt', () => {
  // Bars around dots or stars: '|••••|'. One column each, and three, broken as a smoothed one is.
  const bars = [Array(16).fill('#'), Array.from({ length: 16 }, (_, y) => (y < 2 || y > 13 ? '.#.' : y % 5 === 0 ? '##.' : '###'))];
  for (const bar of bars) {
    for (const mark of [DOT, STAR]) {
      const lower = [...Array(6).fill('.....'), ...mark];
      const row = field([bar, lower, lower, lower, lower, bar], 9, false);
      for (const typed of [4, 6]) assert.equal(hidTyping(field([], 9, false), row, typed), true, `${typed}`);
    }
  }
});

test('a code of two or three characters is hidden as a longer one is', () => {
  for (const n of [1, 2, 3]) assert.equal(hidTyping(field([], 9), field(Array(n).fill(DOT), 9), n), true, `${n}`);
  // Stars, as a terminal's prompt shows, and dots that touch.
  assert.equal(hidTyping(field([], 9), field(Array(3).fill(STAR), 9), 3), true);
  assert.equal(hidTyping(field([], 9), field(Array(3).fill(DOT), 5), 3), true);
});

test('one star is hidden where a digit was typed, and a digit that shows is not', () => {
  for (const digit of [SEVEN, FOUR]) assert.equal(hidTyping(field([], 9), field([digit], 9), 1, true), false);
  assert.equal(hidTyping(field([], 9), field([STAR], 9), 1, true), true);
  // Of another character it may be the picture.
  assert.equal(hidTyping(field([], 9), field([STAR], 9), 1), false);
});

test('the edge of a list that opens under an address is no row of marks, and dots beside such an edge are', () => {
  // A dark edge as wide as the page, with slivers of the words it covers here and there.
  const [w, h] = [900, 60];
  const wide = (from: Pixels | null, slivers: readonly number[], mark: readonly string[]): Pixels => {
    const rgb = new Uint8Array(w * h * 3).fill(255);
    if (from !== null) for (let y = 0; y < 30; y++) for (let x = 0; x < W; x++) rgb.set(from.rgb.subarray((y * W + x) * 3, (y * W + x) * 3 + 3), (y * w + x) * 3);
    if (slivers.length > 0) for (let x = 5; x < 890; x++) for (let y = 40; y < 50; y++) rgb.set([200, 200, 200], (y * w + x) * 3);
    for (const at of slivers) mark.forEach((row, y) => [...row].forEach((c, x) => c === '#' && rgb.set([20, 20, 30], ((43 + y) * w + at + x) * 3)));
    return { width: w, height: h, rgb };
  };
  const sliver = ['####', '####', '.###'];
  const page = wide(null, [], sliver);
  assert.equal(hidTyping(page, wide(field(LETTERS, 9), [20, 400, 780, 860], sliver), 5), false);
  // Eight dots, each blurred into another shape, and a sliver far from them on the same edge.
  const dots = [20, 29, 38, 47, 56, 65, 74, 83];
  assert.equal(hidTyping(page, wide(field(LETTERS, 9), [...dots, 780], sliver), 8), true);
  assert.equal(hidTyping(page, wide(null, [...dots, 780], sliver), 8), true);
});

test('what the picture does not show for certain is hidden: blurred marks, a change that is not the typing', () => {
  // A lossy codec's: each mark another shape, and grey between them.
  const blurred = field([DOT, DOT.slice(1), ['.####', '#####', '#####', '.###.'], DOT], 7);
  for (let x = 20; x < 46; x++) if (blurred.rgb[(22 * W + x) * 3] === 255) blurred.rgb.set([190, 190, 190], (22 * W + x) * 3);
  assert.equal(hidTyping(field([], 9), blurred, 4), true);
  // A clock as long as what was typed ticks where nothing else changes, and beside a field's dots.
  const clock = (p: Pixels, digits: (readonly string[])[]) => {
    digits.forEach((rows, k) => rows.forEach((row, y) => [...row].forEach((c, x) => c === '#' && p.rgb.set([20, 20, 30], ((40 + y) * W + 120 + k * 9 + x) * 3))));
    return p;
  };
  const [then, now] = [[FOUR, SEVEN, FOUR, SEVEN], [SEVEN, FOUR, SEVEN, FOUR]];
  assert.equal(hidTyping(clock(field([], 9), then), clock(field([], 9), now), 4), true);
  assert.equal(hidTyping(clock(field([], 9), then), clock(field(Array(4).fill(DOT), 9), now), 4), true);
  assert.equal(hidTyping(clock(field([], 9), then), clock(field([FOUR, SEVEN, SEVEN, FOUR], 9), now), 4), false);
  // A clock's one digit changed beside a prompt that shows nothing of eight characters.
  assert.equal(hidTyping(field([FOUR], 9, false), field([SEVEN], 9, false), 8), true);
});

test('typing that shows nothing is hidden: a prompt for a password, however short, and a picture that cannot be compared', () => {
  assert.equal(hidTyping(field([], 9, false), field([], 9), 8), true);
  assert.equal(hidTyping(field([], 9), field([], 9), 1), true);
  // A desktop resized meanwhile.
  assert.equal(hidTyping({ width: 1, height: 1, rgb: new Uint8Array(3) }, field([], 9), 8), true);
});

test('the caret among the marks is no mark, and a mark is not taken for one', () => {
  // Four typed, the caret put back between them.
  const among = field(Array(4).fill(DOT), 9, false);
  for (let y = 14; y < 32; y++) among.rgb.set([20, 20, 30], (y * W + 20 + 2 * 9 - 2) * 3);
  assert.equal(hidTyping(field([], 9), among, 4), true);
  // A thin letter among like ones ("oo1oo") is one too: they have holes, as no mark has.
  const thin = [RING, RING, ['#', '#', '#', '#', '#'], RING, RING];
  assert.equal(hidTyping(field([], 9), field(thin, 7, false), 5), false);
});
