// Tests of frames.mjs, the benchmark's reading of pictures, on pictures drawn here:
// `node --test bench/frames.test.mjs` (the check bench.frames).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { changed, content, dominant, firstPicture, keyLatency, pictureStats, realPicture, samples } from './frames.mjs';

const W = 64;
const H = 40;
const REGION = { x: 0, y: 0, width: W, height: H };

/** A picture of one colour, with rectangles drawn on it: [x, y, w, h, [r, g, b]]. */
function picture(bg, rects = [], noise = 0) {
  const data = new Uint8ClampedArray(W * H * 4);
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      let c = bg;
      for (const [rx, ry, rw, rh, rc] of rects) if (x >= rx && x < rx + rw && y >= ry && y < ry + rh) c = rc;
      const i = (y * W + x) * 4;
      const n = noise ? ((x * 7 + y * 13) % (2 * noise)) - noise : 0;
      data[i] = c[0] + n;
      data[i + 1] = c[1] + n;
      data[i + 2] = c[2] + n;
      data[i + 3] = 255;
    }
  }
  return { width: W, height: H, data };
}

const BLACK = [0, 0, 0];
const WHITE = [255, 255, 255];
const GREY = [128, 128, 128];
const id = (f) => f.img;

test('samples are clipped to the picture and every STEP-th pixel', () => {
  const img = picture(BLACK);
  assert.equal(samples(img, REGION, 2).length, (W / 2) * (H / 2));
  assert.equal(samples(img, { x: 60, y: 36, width: 100, height: 100 }, 1).length, 4 * 4);
  assert.equal(samples(img, { x: -10, y: -10, width: 12, height: 12 }, 1).length, 2 * 2);
});

test('JPEG-sized noise is no change; a glyph is', () => {
  const a = picture(BLACK);
  const pts = samples(a, REGION, 1);
  assert.equal(changed(a, picture(BLACK, [], 20), pts), 0);
  assert.ok(changed(a, picture(BLACK, [[10, 10, 4, 8, WHITE]]), pts) > 0);
});

test('the background is the commonest colour, and content is what differs from it', () => {
  const img = picture(BLACK, [[0, 0, 8, 8, WHITE]]);
  const pts = samples(img, REGION, 1);
  assert.deepEqual(dominant(img, pts), [4, 4, 4]);
  assert.equal(content(img, pts).length, 64);
  // A blank picture: all of it is what must be shown.
  assert.equal(content(picture(GREY), pts).length, pts.length);
});

test('the first picture is the first frame that shows 90 % of what settles', () => {
  const prompt = [[2, 2, 20, 4, WHITE]];
  const frames = [
    { t: 0, img: picture(WHITE) }, // the page before the click
    { t: 100, img: picture(GREY) }, // connecting
    { t: 200, img: picture(BLACK) }, // a blank terminal: no content yet
    { t: 300, img: picture(BLACK, [[2, 2, 10, 4, WHITE]]) }, // half the prompt
    { t: 400, img: picture(BLACK, prompt, 10) }, // the prompt (JPEG noise)
    { t: 900, img: picture(BLACK, prompt) }, // settled
  ];
  assert.equal(firstPicture(frames, 50, REGION, id), 350);
  // Frames before the click don't count, even when they match.
  assert.equal(firstPicture([{ t: 0, img: picture(BLACK, prompt) }, ...frames.slice(1)], 50, REGION, id), 350);
  assert.equal(firstPicture([], 0, REGION, id), null);
});

test('a key is seen at the first frame that shows half of what it changed', () => {
  const before = picture(BLACK, [[10, 10, 4, 8, WHITE]]); // the cursor
  const echo = [[10, 10, 4, 8, GREY], [14, 10, 4, 8, WHITE]]; // the glyph, and the cursor moved on
  const frames = [
    { t: 0, img: before },
    { t: 40, img: before }, // a frame for something else: nothing changed yet
    { t: 70, img: picture(BLACK, echo, 10) },
    { t: 400, img: picture(BLACK, echo) },
  ];
  assert.equal(keyLatency(frames, 20, REGION, id), 50);
  // Nothing changed: the key was lost, not instant.
  assert.equal(keyLatency([{ t: 0, img: before }, { t: 400, img: before }], 20, REGION, id), null);
  // No frame before the key: nothing to compare with.
  assert.equal(keyLatency(frames.slice(2), 20, REGION, id), null);
});

test('a cursor that blinks off in the settled picture still finds the glyph', () => {
  const cursor = [10, 10, 4, 8, WHITE];
  const glyph = [10, 10, 4, 8, GREY];
  const frames = [
    { t: 0, img: picture(BLACK, [cursor]) },
    { t: 60, img: picture(BLACK, [glyph, [14, 10, 4, 8, WHITE]]) },
    { t: 600, img: picture(BLACK, [glyph]) }, // the cursor blinked off
  ];
  assert.equal(keyLatency(frames, 10, REGION, id), 50);
});

test('an empty or one-colour region is no real picture; a prompt or a desktop is', () => {
  // A connected terminal that has drawn nothing, and a desktop that is still black.
  const blank = pictureStats(picture(BLACK), REGION);
  assert.deepEqual(blank, { points: (W / 2) * (H / 2), content: 0, colours: 1 });
  for (const protocol of ['ssh', 'vnc', 'rdp']) assert.equal(realPicture(blank, protocol), false);
  // A prompt: a few glyphs on the terminal's background.
  const prompt = pictureStats(picture(BLACK, [[2, 2, 24, 6, WHITE]], 10), REGION);
  assert.equal(realPicture(prompt, 'ssh'), true);
  // ... which is far too little to be a desktop.
  assert.equal(realPicture(prompt, 'vnc'), false);
  // A desktop: a wallpaper of many colours, a panel and a window.
  const data = picture(GREY).data;
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      const i = (y * W + x) * 4;
      if (y < 4) continue; // the panel, one colour
      data[i] = (x * 4) & 255;
      data[i + 1] = (y * 6) & 255;
      data[i + 2] = ((x + y) * 3) & 255;
    }
  }
  const desktop = pictureStats({ width: W, height: H, data }, REGION);
  assert.ok(desktop.colours >= 12 && desktop.content > 0.5, JSON.stringify(desktop));
  assert.equal(realPicture(desktop, 'vnc'), true);
  assert.equal(realPicture(desktop, 'rdp'), true);
  // No points at all (a region off the page) is nothing.
  assert.equal(realPicture(pictureStats(picture(WHITE), { x: 500, y: 500, width: 10, height: 10 }), 'ssh'), false);
});
