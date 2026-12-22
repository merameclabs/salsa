import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MAX_CSS_CURSOR, cursorCss, cursorKeyword, drawnCursor, invertsPixels } from './cursor.ts';

const URL = 'blob:https://127.0.0.1:8443/1b2c';
const shape = (width: number, height: number, hot_x: number, hot_y: number) => ({ width, height, hot_x, hot_y });

test('a cursor at scale 2 is an image-set at 2x with its hot spot in CSS pixels', () => {
  assert.equal(cursorCss(URL, shape(32, 32, 7, 15), 2, false, true), `image-set(url("${URL}") 2x) 3 7, default`);
  assert.equal(cursorCss(URL, shape(64, 64, 0, 0), 2, false, true), `image-set(url("${URL}") 2x) 0 0, default`);
  // Another factor: the number as it is, the hot spot floored.
  assert.equal(cursorCss(URL, shape(48, 48, 10, 11), 1.5, false, true), `image-set(url("${URL}") 1.5x) 6 7, default`);
  // A capped desktop's factor under 1 shows the image larger, its hot spot too.
  assert.equal(cursorCss(URL, shape(16, 16, 7, 15), 0.75, false, true), `image-set(url("${URL}") 0.75x) 9 20, default`);
});

test('at scale 1 a cursor is a url with its hot spot, as before', () => {
  assert.equal(cursorCss(URL, shape(32, 32, 7, 15), 1, false, true), `url(${URL}) 7 15, default`);
  assert.equal(cursorCss(URL, shape(1, 1, 0, 0), 1, false, true), `url(${URL}) 0 0, default`);
  // No shape is none, at any factor, for any page.
  assert.equal(cursorCss(URL, shape(0, 0, 0, 0), 1, false, true), 'none');
  assert.equal(cursorCss(URL, shape(0, 0, 0, 0), 2, false, false), 'none');
  assert.equal(cursorKeyword(shape(0, 16, 0, 0), 1, false, true), 'none');
  // A factor that isn't one is 1.
  assert.equal(cursorCss(URL, shape(32, 32, 7, 15), 0, false, true), `url(${URL}) 7 15, default`);
});

test('a cursor over 32 CSS pixels, or one that inverts, is drawn by the page that controls the session', () => {
  assert.equal(MAX_CSS_CURSOR, 32);
  assert.equal(drawnCursor(shape(32, 32, 0, 0), 1, false), false, '32 shows as CSS');
  assert.equal(drawnCursor(shape(33, 8, 0, 0), 1, false), true);
  assert.equal(drawnCursor(shape(8, 33, 0, 0), 1, false), true);
  // By its CSS size: a 64-px shape is CSS's at 2, and a 66-px one isn't.
  assert.equal(drawnCursor(shape(64, 64, 0, 0), 2, false), false);
  assert.equal(drawnCursor(shape(66, 8, 0, 0), 2, false), true);
  assert.equal(drawnCursor(shape(32, 32, 0, 0), 0.75, false), true, 'over 32 CSS px at 0.75');
  // An XOR cursor is drawn at any size; no shape never is.
  assert.equal(drawnCursor(shape(16, 16, 0, 0), 1, true), true);
  assert.equal(drawnCursor(shape(0, 0, 0, 0), 1, true), false);
  // The controller's CSS cursor is then none; a viewer's, which nothing draws, the default arrow.
  assert.equal(cursorCss(URL, shape(48, 48, 0, 0), 1, false, true), 'none');
  assert.equal(cursorCss(URL, shape(48, 48, 0, 0), 1, false, false), 'default');
  assert.equal(cursorCss(URL, shape(16, 16, 0, 0), 1, true, true), 'none');
  assert.equal(cursorCss(URL, shape(16, 16, 0, 0), 1, true, false), 'default');
});

test('a cursor over 128 CSS pixels is the default arrow', () => {
  // Where nothing draws it, a viewer's page: Chrome ignores a CSS cursor over 128 CSS px.
  assert.equal(cursorCss(URL, shape(129, 32, 0, 0), 1, false, false), 'default');
  assert.equal(cursorCss(URL, shape(258, 32, 0, 0), 2, false, false), 'default');
  // The page that controls the session draws it instead.
  assert.equal(cursorCss(URL, shape(129, 32, 0, 0), 1, false, true), 'none');
});

test("an inverting pixel is SWP's transparent white, and no other", () => {
  const px = (...rgba: number[][]) => Uint8Array.from(rgba.flat());
  assert.equal(invertsPixels(px([0, 0, 0, 0], [255, 255, 255, 0])), true);
  assert.equal(invertsPixels(px([255, 255, 255, 255], [0, 0, 0, 0])), false, 'opaque white and clear');
  assert.equal(invertsPixels(px([255, 255, 254, 0], [255, 0, 255, 0])), false, 'clear, not white');
  assert.equal(invertsPixels(px([255, 255, 255, 1])), false, 'white, nearly clear');
  assert.equal(invertsPixels(new Uint8Array(0)), false);
});
