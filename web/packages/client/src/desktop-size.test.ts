import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MAX_DESKTOP_AREA, desktopRequest, desktopSize, middle, shownFactor } from './desktop-size.ts';

test("an rdp open asks for the panel's size, even and clamped", () => {
  assert.deepEqual(desktopSize(1024, 768), [1024, 768]);
  assert.deepEqual(desktopSize(1281, 721), [1280, 721], 'the width rounded down to even');
  assert.deepEqual(desktopSize(1280.9, 720.6), [1280, 720], 'whole pixels');
  assert.deepEqual(desktopSize(150, 90), [200, 200], 'at least 200 on a side');
  assert.deepEqual(desktopSize(201, 199), [200, 200]);
  assert.deepEqual(desktopSize(9000, 10000), [8192, 8192], 'at most 8192');
  assert.deepEqual(desktopSize(0, 0), [200, 200], 'a hidden panel');
  assert.deepEqual(desktopSize(Number.NaN, 300), [200, 300]);
});

test("the request is the box's device pixels, its width even, with the scale of desktop pixels per CSS pixel", () => {
  assert.deepEqual(desktopRequest(1280, 800, 2), { width: 2560, height: 1600, scale: 200, k: 2 });
  assert.deepEqual(desktopRequest(1001.5, 700, 1.25), { width: 1250, height: 875, scale: 125, k: 1.25 });
  // At a ratio of 1 it is the box's CSS pixels, at scale 100.
  assert.deepEqual(desktopRequest(1024, 768, 1), { width: 1024, height: 768, scale: 100, k: 1 });
  assert.deepEqual(desktopRequest(1281.7, 721.9, 1), { width: 1280, height: 721, scale: 100, k: 1 });
  // Floored throughout: never more than the box holds.
  const r = desktopRequest(801.7, 500.4, 2);
  assert.deepEqual([r.width, r.height], [1602, 1000]);
  assert.ok(r.width / r.k <= 801.7 && r.height / r.k <= 500.4);
  assert.deepEqual(desktopRequest(801.33, 500, 1.5), { width: 1200, height: 750, scale: 150, k: 1.5 });
});

test('a box over 3840 × 2160 device pixels is asked for at that area, and shown scaled', () => {
  const r = desktopRequest(2560, 1440, 2);
  assert.deepEqual(r, { width: 3840, height: 2160, scale: 150, k: 1.5 });
  // Another aspect keeps its own, under the area.
  const tall = desktopRequest(1600, 2400, 2);
  assert.ok(tall.width * tall.height <= MAX_DESKTOP_AREA, `${tall.width}x${tall.height}`);
  assert.ok(tall.width * tall.height > MAX_DESKTOP_AREA * 0.99);
  assert.ok(Math.abs(tall.width / tall.height - 1600 / 2400) < 0.002);
  assert.ok(tall.k < 2 && tall.k > 1);
  assert.equal(tall.scale, Math.round(100 * tall.k));
  // Exactly the area is not scaled.
  assert.deepEqual(desktopRequest(3840, 2160, 1), { width: 3840, height: 2160, scale: 100, k: 1 });
  // A 4K box at 1 is scaled too: its k is under 1, and the scale stays at its floor.
  const big = desktopRequest(5120, 2880, 1);
  assert.deepEqual([big.width, big.height, big.scale], [3840, 2160, 100]);
  assert.equal(big.k, 0.75);
});

test('each side stays within 200–8192, and the scale within 100–500', () => {
  assert.deepEqual(desktopRequest(50, 60, 1), { width: 200, height: 200, scale: 100, k: 1 });
  assert.deepEqual(desktopRequest(0, 0, 2), { width: 200, height: 200, scale: 200, k: 2 });
  assert.deepEqual(desktopRequest(Number.NaN, 300, 1), { width: 200, height: 300, scale: 100, k: 1 });
  // A narrow, tall box under the area: its height is capped at 8192.
  const r = desktopRequest(150, 5000, 2);
  assert.deepEqual([r.width, r.height], [300, 8192]);
  // A ratio under 1 (zoomed out) asks for fewer pixels, at scale 100.
  assert.deepEqual(desktopRequest(1000, 800, 0.5), { width: 500, height: 400, scale: 100, k: 0.5 });
  // Over 5: the scale stays at 500.
  const six = desktopRequest(200, 200, 6);
  assert.equal(six.scale, 500);
  // A ratio that isn't one is 1.
  assert.deepEqual(desktopRequest(1024, 768, 0), { width: 1024, height: 768, scale: 100, k: 1 });
  assert.deepEqual(desktopRequest(1024, 768, Number.NaN), { width: 1024, height: 768, scale: 100, k: 1 });
});

test('a fitted desktop larger than its box shows at the factor that fits it whole, and never larger than at 100%', () => {
  // A 1280 × 800 vnc desktop in a 1000 × 700 box: its width decides.
  assert.equal(shownFactor(1, [1000, 700], [1280, 800]), 1.28);
  // Its height decides in a wide box.
  assert.equal(shownFactor(1, [1600, 400], [1280, 800]), 2);
  // One that fits, on either side or both, shows at 100%: k.
  assert.equal(shownFactor(1, [1280, 800], [1280, 800]), 1);
  assert.equal(shownFactor(1, [2000, 2000], [1280, 800]), 1);
  // The owner's k (2 at a ratio of 2) is its 100%: a surface it asked for fits at it.
  assert.equal(shownFactor(2, [640, 400], [1280, 800]), 2);
  // A surface larger than asked (a host that kept its size) is fitted.
  assert.equal(shownFactor(2, [500, 400], [1280, 800]), 2.56);
  // At 100% (no box), before a surface, or in a box of no size: k.
  assert.equal(shownFactor(1, null, [1280, 800]), 1);
  assert.equal(shownFactor(1.5, [100, 100], null), 1.5);
  assert.equal(shownFactor(1, [0, 0], [1280, 800]), 1);
  assert.equal(shownFactor(1, [Number.NaN, 300], [1280, 800]), 1);
  // The canvas it gives is within the box.
  for (const [bw, bh, sw, sh] of [[997, 613, 1280, 800], [1199.5, 701.25, 4096, 2160], [333, 777, 1920, 1080]] as const) {
    const f = shownFactor(1, [bw, bh], [sw, sh]);
    assert.ok(sw / f <= bw + 1e-9 && sh / f <= bh + 1e-9, `${sw}x${sh} in ${bw}x${bh}`);
  }
});

test('a desktop that fits its box stands in its middle, on whole device pixels; a larger one starts at its top left', () => {
  // Smaller on both sides: half the room left over, on each.
  assert.deepEqual(middle([1000, 700], 800, 600, 1), [100, 50]);
  // Fitted: as wide as the box, the room above and below it.
  assert.deepEqual(middle([1190, 712], 1190, 500, 1), [0, 106]);
  assert.deepEqual(middle([1190, 712], 949.3333, 712.0000001, 1), [120, 0]);
  // Half a pixel of room is not a margin of half a pixel: a desktop pixel stays on a device pixel.
  assert.deepEqual(middle([1001, 701], 800, 600, 1), [100, 50]);
  assert.deepEqual(middle([1001, 701], 800, 600, 2), [100.5, 50.5]);
  assert.deepEqual(middle([1001, 700], 800, 600, 1.25), [100, 49.6]);
  assert.deepEqual(middle([1003, 700], 800, 600, 1.25), [100.8, 49.6]);
  // Larger than the box on a side (100%, scrolling), or with no box: where it was.
  assert.deepEqual(middle([1000, 700], 1600, 600, 1), [0, 0]);
  assert.deepEqual(middle([1000, 700], 800, 1000, 1), [0, 0]);
  assert.deepEqual(middle(null, 800, 600, 1), [0, 0]);
  // A ratio that is none counts as 1.
  assert.deepEqual(middle([1000, 700], 800, 600, 0), [100, 50]);
  assert.deepEqual(middle([1000, 700], 800, 600, Number.NaN), [100, 50]);
});
