import assert from 'node:assert/strict';
import { test } from 'node:test';

import { cardAt } from './marks.ts';

/** Shown sizes of a desktop: the app fitted and at 100%, a narrow window, the MCP Apps live view. */
const LAYERS: [number, number][] = [
  [1280, 960],
  [891, 668],
  [600, 450],
  [400, 300],
];
/** A card's sizes: a badge and an X, a label, a note's sentence, a note at its 280 characters. */
const CARDS: [number, number][] = [
  [70, 22],
  [240, 22],
  [288, 60],
  [288, 170],
];

/** Whether a card at `at`, `cw` × `ch`, overlaps the rect. */
function covers([l, t]: [number, number], cw: number, ch: number, [x, y, w, h]: [number, number, number, number]): boolean {
  return l < x + w && x < l + cw && t < y + h && y < t + ch;
}

test("a mark's card is inside the layer wherever the mark is, and beside it where there is room", () => {
  for (const [w, h] of LAYERS) {
    for (const [cw0, ch0] of CARDS) {
      // The layer bounds the card's size (max-width and max-height, 4 px from each edge).
      const cw = Math.min(cw0, w - 8);
      const ch = Math.min(ch0, h - 8);
      for (let fx = 0; fx <= 1; fx += 0.05) {
        for (let fy = 0; fy <= 1; fy += 0.05) {
          const x = Math.round(fx * w);
          const y = Math.round(fy * h);
          const inside = ([l, t]: [number, number], what: string) => {
            const at = `${what} at (${x}, ${y}) in ${w}x${h}, card ${cw}x${ch}: (${l}, ${t})`;
            assert.ok(l >= 4 && l + cw <= w - 4, at);
            assert.ok(t >= 4 && t + ch <= h - 4, at);
          };
          // A point or a note: the card beside it, never over it while it fits beside it.
          const point = cardAt(w, h, [x, y, 0, 0], cw, ch);
          inside(point, 'a point');
          if (cw + 14 <= w / 2 && ch + 14 <= h / 2) {
            assert.ok(!covers(point, cw, ch, [x - 1, y - 1, 2, 2]), `a point at (${x}, ${y}) under its card`);
          }
          // A box or a circle, 20% of the layer, wherever it fits on it.
          const [rw, rh] = [Math.round(w / 5), Math.round(h / 5)];
          if (x + rw > w || y + rh > h) continue;
          const box = cardAt(w, h, [x, y, rw, rh], cw, ch);
          inside(box, 'a box');
          if (y - ch - 8 >= 0 || y + rh + ch + 8 <= h) {
            assert.ok(!covers(box, cw, ch, [x, y, rw, rh]), `a box at (${x}, ${y}) under its card`);
          }
        }
      }
    }
  }
});

test('a card opens below and right of a point, above a box, and flips where that runs off the layer', () => {
  // A point in the open: below and right.
  assert.deepEqual(cardAt(1000, 800, [100, 100, 0, 0], 200, 50), [110, 110]);
  // Near the right edge: to its left; near the bottom: above it.
  assert.deepEqual(cardAt(1000, 800, [900, 100, 0, 0], 200, 50), [690, 110]);
  assert.deepEqual(cardAt(1000, 800, [100, 780, 0, 0], 200, 50), [110, 720]);
  // A box: above it, its left edge with the box's; at the top, below it; at the right, shifted in.
  assert.deepEqual(cardAt(1000, 800, [300, 300, 100, 40], 200, 50), [300, 246]);
  assert.deepEqual(cardAt(1000, 800, [300, 10, 100, 40], 200, 50), [300, 54]);
  assert.deepEqual(cardAt(1000, 800, [900, 300, 100, 40], 200, 50), [796, 246]);
  // A card wider than the layer leaves room only at the left: it starts there.
  assert.deepEqual(cardAt(100, 800, [50, 300, 0, 0], 200, 50), [4, 310]);
});
