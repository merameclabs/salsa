// Tests of frames.mjs, the benchmark's reading of pictures, on pictures drawn here:
// `node --test bench/frames.test.mjs` (the check bench.frames).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { changed, content, dominant, firstPicture, keyLatency, pictureStats, realPicture, samples, typedEdge, typedLatencies } from './frames.mjs';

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

// --- The motion scene and the pictures' comparison ----------------------------------------------------
import { CODE, codeAge, compare, motionStats, psnr, readCode, sharpAt, sharpFrom } from './frames.mjs';

/** A picture with motion.py's strip for `ms` at (x0, y0), at `scale`. */
function strip(ms, x0 = 10, y0 = 6, scale = 1, noise = 0) {
  const w = Math.ceil((x0 + 480 + 10) * scale);
  const h = Math.ceil((y0 + 60) * scale);
  const data = new Uint8ClampedArray(w * h * 4).fill(90);
  const v = ms & 0xffff;
  const check = ((v >> 12) + (v >> 8) + (v >> 4) + v + 5) & 0xf;
  const bits = [];
  for (let i = 0; i < 16; i++) bits.push((v >> (15 - i)) & 1);
  for (let i = 0; i < 4; i++) bits.push((check >> (3 - i)) & 1);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const rx = x / scale - x0;
      const ry = y / scale - y0;
      if (rx < 0 || rx >= 480 || ry < 0 || ry >= CODE.strip) continue;
      const n = noise ? ((x * 7 + y * 13) % (2 * noise)) - noise : 0;
      const c = (bits[Math.floor(rx / CODE.block)] ? 255 : 0) + n;
      const i = (y * w + x) * 4;
      data[i] = data[i + 1] = data[i + 2] = c;
    }
  }
  return { width: w, height: h, data };
}

test('a frame\'s time is read from its strip, through noise and at half size', () => {
  for (const ms of [0, 1, 0xabcd, 65535, 1798050353595]) {
    assert.equal(readCode(strip(ms), 10, 6), ms & 0xffff);
    assert.equal(readCode(strip(ms, 10, 6, 1, 30), 10, 6), ms & 0xffff);
    assert.equal(readCode(strip(ms, 10, 6, 0.5), 10, 6, 0.5), ms & 0xffff);
  }
  // No strip there (a grey picture), a window off the picture, and a strip torn between two frames.
  assert.equal(readCode(picture(GREY), 0, 0), null);
  assert.equal(readCode(picture(BLACK), 0, 0), null);
  assert.equal(readCode(picture(WHITE), 0, 0), null);
  assert.equal(readCode(strip(5), 400, 6), null);
  const torn = strip(0x00ff);
  const other = strip(0xff00);
  for (let y = 0; y < torn.height; y++) {
    for (let x = 0; x < torn.width / 2; x++) {
      const i = (y * torn.width + x) * 4;
      torn.data[i] = torn.data[i + 1] = torn.data[i + 2] = other.data[i];
    }
  }
  assert.equal(readCode(torn, 10, 6), null);
});

test('a frame\'s age wraps with the code', () => {
  assert.equal(codeAge(1000, 900), 100);
  assert.equal(codeAge(65536 + 20, 65530), 26);
  assert.equal(codeAge(1798050353595, (1798050353595 - 250) & 0xffff), 250);
  // A frame read a moment before its own time (two clocks' rounding) is a little negative, not a minute old.
  assert.equal(codeAge(1000, 1003), -3);
});

test('motion: distinct frames a second, the longest freeze, the median age', () => {
  const readings = [];
  // 30 frames a second for a second, each seen 40 ms after it was made, twice (a 60 Hz watcher)…
  for (let k = 0; k < 30; k++) {
    const made = 10000 + k * 33;
    readings.push({ t: made + 40, code: made & 0xffff }, { t: made + 56, code: made & 0xffff });
  }
  // … then nothing new for 500 ms, then one more.
  readings.push({ t: 11500, code: null }, { t: 11540, code: (11500) & 0xffff });
  const s = motionStats(readings, 10000, 12000);
  assert.equal(s.frames, 31);
  assert.equal(s.fps, 15.5);
  assert.equal(s.lag_ms, 40);
  assert.equal(s.freeze_ms, 11540 - (10000 + 29 * 33 + 40));
  // Nothing read at all: one long freeze.
  assert.deepEqual(motionStats([{ t: 10500, code: null }], 10000, 12000), { fps: 0, freeze_ms: 2000, lag_ms: null, frames: 0 });
});

test('pictures compared: the same, nearly the same, and another', () => {
  const a = picture(BLACK, [[8, 8, 24, 16, WHITE]]);
  const rgb = { width: W, height: H, channels: 3, data: new Uint8Array(W * H * 3) };
  for (let i = 0; i < W * H; i++) rgb.data.set(a.data.subarray(i * 4, i * 4 + 3), i * 3);
  // An RGBA picture against the same in RGB, as the target's framebuffer comes.
  assert.deepEqual(compare(a, rgb), { psnr_db: 99, exact_pct: 100, ssim: 1 });
  const noisy = compare(picture(BLACK, [[8, 8, 24, 16, WHITE]], 6), rgb);
  assert.ok(noisy.psnr_db > 30 && noisy.psnr_db < 50, String(noisy.psnr_db));
  assert.ok(noisy.exact_pct < 100 && noisy.ssim > 0.7 && noisy.ssim < 1, JSON.stringify(noisy));
  const other = compare(picture(GREY), rgb);
  assert.ok(other.psnr_db < 15 && other.exact_pct === 0 && other.ssim < 0.5, JSON.stringify(other));
  assert.throws(() => psnr(a, { width: 2, height: 2, data: new Uint8Array(16) }));
});

test('sharp is when the picture reached its settled quality and stayed', () => {
  const series = [{ t: 100, psnr: 20 }, { t: 200, psnr: 31 }, { t: 300, psnr: 27 }, { t: 400, psnr: 39.7 }, { t: 500, psnr: 40 }, { t: 900, psnr: 40 }];
  assert.equal(sharpAt(series, 50), 350);
  assert.equal(sharpAt([{ t: 100, psnr: 99 }, { t: 200, psnr: 99 }], 150), 0);
  assert.equal(sharpAt([], 0), null);
});

test('sharp from is the first picture from which every one is at the mark, the last too', () => {
  const at = (...db) => db.map((psnr, i) => ({ t: 100 * (i + 1), psnr }));
  // Sharp from the third on.
  assert.equal(sharpFrom(at(14, 30, 46, 52, 52), 50, 45), 250);
  // Sharp at once.
  assert.equal(sharpFrom(at(52, 52), 50, 45), 50);
  assert.equal(sharpFrom(at(52), 150, 45), 0);
  // Sharp, then the motion's last seconds (a page behind), then sharp: from the last of it.
  assert.equal(sharpFrom(at(52, 52, 52, 14, 13, 28, 47, 47), 0, 45), 700);
  // The mark itself counts; just under it doesn't.
  assert.equal(sharpFrom(at(44.99, 45), 0, 45), 200);
  // Never, and sharp that didn't stay.
  assert.equal(sharpFrom(at(20, 31, 31), 0, 45), null);
  assert.equal(sharpFrom(at(20, 52, 52, 31), 0, 45), null);
  assert.equal(sharpFrom([], 0, 45), null);
});

test('a line typed without a pause: each key is timed to the frame that first shows it', () => {
  // Characters 4 wide, the first at x = 8; the cursor is a block one cell past the last.
  const line = (n) => picture(BLACK, [[8, 10, 4 * n, 6, WHITE], [8 + 4 * n, 10, 4, 6, GREY]]);
  const before = line(0);
  assert.equal(typedEdge(before, before, REGION), null);
  assert.equal(typedEdge(line(1), before, REGION), 15);
  assert.equal(typedEdge(line(3), before, REGION), 23);
  // Five keys, 100 ms apart from t = 1000. The page shows one 30 ms after its key, then
  // nothing until the third and fourth come together, then the last.
  const keys = [1000, 1100, 1200, 1300, 1400];
  const shown = [[900, 0], [1030, 1], [1130, 2], [1330, 4], [1350, 4], [1440, 5]];
  const edges = shown.map(([t, n]) => ({ t, x: typedEdge(line(n), before, REGION) }));
  assert.deepEqual(typedLatencies(edges, keys), [30, 30, 130, 30, 40]);
  // A cursor that isn't drawn changes nothing: the count is back from the settled line.
  const bare = (n) => picture(BLACK, [[8, 10, 4 * n, 6, WHITE]]);
  const plain = shown.map(([t, n]) => ({ t, x: typedEdge(bare(n), bare(0), REGION) }));
  assert.deepEqual(typedLatencies(plain, keys), [30, 30, 130, 30, 40]);
  // Nor does a cursor that is gone in the last pictures: the count is back from the furthest
  // the line reached.
  const gone = [...edges, { t: 2000, x: typedEdge(bare(5), before, REGION) }];
  assert.deepEqual(typedLatencies(gone, keys), [30, 30, 130, 30, 40]);
  // A page that never showed anything has no times.
  assert.deepEqual(typedLatencies([{ t: 1, x: null }], [0]), [null]);
});
