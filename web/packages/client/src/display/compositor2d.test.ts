import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type Canvas2d, Compositor2d, type Context2d, type ReadFrame } from './compositor2d.ts';
import { TILE, type Tile } from './tiles.ts';

// The 2D compositor against a plain model of what the WebGL2 compositor does (compositor.ts):
// each operation on whole pixels, and the output black under the placed surfaces in placement
// order. Against salsa frame itself, frame by frame on the fixtures: desktop-passthrough.spec.ts
// and desktop-interop.spec.ts, with the 2D compositor asked for.

type Put = [number, number, number, number];

/** A canvas that keeps what was put on it, as a canvas does: a resize clears it. */
class FakeCanvas implements Canvas2d {
  #w = 300;
  #h = 150;
  pixels = new Uint8ClampedArray(300 * 150 * 4);
  puts: Put[] = [];
  resizes = 0;
  get width(): number {
    return this.#w;
  }
  set width(w: number) {
    this.#w = w;
    this.#cleared();
  }
  get height(): number {
    return this.#h;
  }
  set height(h: number) {
    this.#h = h;
    this.#cleared();
  }
  #cleared(): void {
    this.resizes += 1;
    this.pixels = new Uint8ClampedArray(this.#w * this.#h * 4);
  }
  getContext(): Context2d {
    return {
      fillStyle: '',
      fillRect: (x, y, w, h) => {
        for (let row = y; row < y + h; row++) {
          for (let col = x; col < x + w; col++) this.pixels.set([0, 0, 0, 255], (row * this.#w + col) * 4);
        }
      },
      putImageData: (image, dx, dy, x, y, w, h) => {
        assert.equal(dx, 0);
        assert.equal(dy, 0);
        this.puts.push([x, y, w, h]);
        for (let row = y; row < y + h; row++) {
          const from = (row * image.width + x) * 4;
          this.pixels.set(image.data.subarray(from, from + w * 4), (row * this.#w + x) * 4);
        }
      },
    };
  }
}

// node has no ImageData: the little the compositor makes of one.
(globalThis as { ImageData?: unknown }).ImageData ??= class {
  readonly data: Uint8ClampedArray;
  readonly width: number;
  readonly height: number;
  constructor(data: Uint8ClampedArray, width: number, height: number) {
    this.data = data;
    this.width = width;
    this.height = height;
  }
};

function setUp(read: ReadFrame = () => assert.fail('no picture here')) {
  const canvas = new FakeCanvas();
  const c = Compositor2d.create(canvas, 'test', read);
  assert.ok(c);
  return { canvas, c };
}

/** `w` × `h` pixels, each different, opaque. */
function noise(w: number, h: number, seed: number): Uint8Array {
  const p = new Uint8Array(w * h * 4);
  let s = seed;
  for (let i = 0; i < p.length; i++) {
    s = (s * 1103515245 + 12345) & 0x7fffffff;
    p[i] = i % 4 === 3 ? 255 : (s >> 16) & 0xff;
  }
  return p;
}

/** The pixel at (x, y) of RGBA `pixels`, `width` wide. */
function at(pixels: ArrayLike<number>, width: number, x: number, y: number): number[] {
  const i = (y * width + x) * 4;
  return [pixels[i]!, pixels[i + 1]!, pixels[i + 2]!, pixels[i + 3]!];
}

test('a surface is opaque black, and its composite and its canvas are the same picture', () => {
  const { canvas, c } = setUp();
  assert.equal(c.composite(), null);
  c.output(8, 4);
  c.create(1, 8, 4);
  c.place(1, 0, 0);
  c.present();
  assert.deepEqual([canvas.width, canvas.height], [8, 4]);
  const composite = c.composite()!;
  assert.deepEqual([composite.width, composite.height], [8, 4]);
  assert.deepEqual([...composite.pixels], Array.from({ length: 8 * 4 * 4 }, (_, i) => (i % 4 === 3 ? 255 : 0)));
  assert.deepEqual([...canvas.pixels], [...composite.pixels]);
});

test('uploads, fills, copies, stores and pastes move whole pixels', () => {
  const { canvas, c } = setUp();
  const [w, h] = [16, 12];
  c.output(w, h);
  c.create(1, w, h);
  c.place(1, 0, 0);
  // The model: the same operations on a plain array of pixels.
  const model = Array.from({ length: w * h }, () => [0, 0, 0, 255]);
  const px = noise(6, 5, 1);
  c.upload(1, [2, 3, 6, 5], px);
  for (let y = 0; y < 5; y++) for (let x = 0; x < 6; x++) model[(y + 3) * w + x + 2] = at(px, 6, x, y);
  c.fill(1, [10, 20, 30], [[0, 0, 3, 2], [14, 10, 2, 2]]);
  for (const [fx, fy, fw, fh] of [[0, 0, 3, 2], [14, 10, 2, 2]] as const) {
    for (let y = fy; y < fy + fh; y++) for (let x = fx; x < fx + fw; x++) model[y * w + x] = [10, 20, 30, 255];
  }
  // A copy within the surface whose rects overlap reads the rect as it was before.
  const before = model.map((p) => [...p]);
  c.copy(1, [2, 3, 6, 5], 1, [[4, 4], [9, 0]]);
  for (const [dx, dy] of [[4, 4], [9, 0]] as const) {
    for (let y = 0; y < 5; y++) for (let x = 0; x < 6; x++) model[(dy + y) * w + dx + x] = before[(3 + y) * w + 2 + x]!;
  }
  c.store(1, 7, [4, 4, 3, 3]);
  const stored = Array.from({ length: 9 }, (_, i) => model[(4 + Math.floor(i / 3)) * w + 4 + (i % 3)]!);
  c.fill(1, [1, 2, 3], [[4, 4, 3, 3]]);
  for (let y = 4; y < 7; y++) for (let x = 4; x < 7; x++) model[y * w + x] = [1, 2, 3, 255];
  c.paste(7, 1, [[0, 9], [13, 0]]);
  for (const [dx, dy] of [[0, 9], [13, 0]] as const) {
    for (let i = 0; i < 9; i++) model[(dy + Math.floor(i / 3)) * w + dx + (i % 3)] = stored[i]!;
  }
  c.evict(7);
  c.paste(7, 1, [[0, 0]]);
  c.present();
  assert.deepEqual([...c.composite()!.pixels], model.flat());
  assert.deepEqual([...canvas.pixels], model.flat());
});

test("Progressive tiles go in rect by rect, from their tile's pixels at the same place", () => {
  const { c } = setUp();
  const [w, h] = [TILE * 2, TILE];
  c.output(w, h);
  c.create(1, w, h);
  c.place(1, 0, 0);
  const tile: Tile = { x: 1, y: 0, rects: [[TILE + 3, 5, TILE + 9, 8], [TILE + 60, 60, TILE + 64, 64]], pixels: noise(TILE, TILE, 2) };
  c.uploadTiles(1, [tile]);
  const got = c.composite()!.pixels;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const inside = tile.rects.some(([x0, y0, x1, y1]) => x >= x0 && x < x1 && y >= y0 && y < y1);
      assert.deepEqual(at(got, w, x, y), inside ? at(tile.pixels, TILE, x - TILE, y) : [0, 0, 0, 255], `${x},${y}`);
    }
  }
});

test('the output is black, then each placed surface in placement order, clipped to it', () => {
  const { canvas, c } = setUp();
  c.output(10, 6);
  c.create(1, 4, 4);
  c.create(2, 8, 8);
  c.create(3, 2, 2);
  c.fill(1, [255, 0, 0], [[0, 0, 4, 4]]);
  c.fill(2, [0, 255, 0], [[0, 0, 8, 8]]);
  c.fill(3, [0, 0, 255], [[0, 0, 2, 2]]);
  // Surface 3 is never placed; 2 is placed first, so 1 shows over it; 2 reaches past the output.
  c.place(2, 5, 2);
  c.place(1, 3, 1);
  c.present();
  const want = (x: number, y: number) => {
    if (x >= 3 && x < 7 && y >= 1 && y < 5) return [255, 0, 0, 255];
    if (x >= 5 && y >= 2) return [0, 255, 0, 255];
    return [0, 0, 0, 255];
  };
  for (const pixels of [c.composite()!.pixels, canvas.pixels]) {
    for (let y = 0; y < 6; y++) for (let x = 0; x < 10; x++) assert.deepEqual(at(pixels, 10, x, y), want(x, y), `${x},${y}`);
  }
  // Placed again, a surface shows on top; a deleted one shows nothing.
  c.place(2, 5, 2);
  c.delete(1);
  c.present();
  for (let y = 0; y < 6; y++) {
    for (let x = 0; x < 10; x++) assert.deepEqual(at(canvas.pixels, 10, x, y), x >= 5 && y >= 2 ? [0, 255, 0, 255] : [0, 0, 0, 255]);
  }
});

test('a present puts only what changed since the last one, and the canvas equals the composite', () => {
  const { canvas, c } = setUp();
  c.output(64, 48);
  c.create(1, 64, 48);
  c.place(1, 0, 0);
  c.present();
  assert.deepEqual(canvas.puts, [[0, 0, 64, 48]]);
  assert.equal(canvas.resizes, 2);
  // Nothing changed: nothing is put.
  c.present();
  assert.equal(canvas.puts.length, 1);
  // Two operations: their rects' bounding box, once.
  c.upload(1, [10, 12, 4, 3], noise(4, 3, 3));
  c.fill(1, [9, 9, 9], [[20, 30, 2, 2]]);
  c.present();
  assert.deepEqual(canvas.puts[1], [10, 12, 12, 20]);
  assert.deepEqual([...canvas.pixels], [...c.composite()!.pixels]);
  // What a skipped present left (fast-forward) is in the next one; a composite read between
  // them takes nothing from it.
  c.fill(1, [1, 1, 1], [[0, 0, 1, 1]]);
  c.composite();
  c.fill(1, [2, 2, 2], [[63, 47, 1, 1]]);
  c.present();
  assert.deepEqual(canvas.puts[2], [0, 0, 64, 48]);
  assert.deepEqual([...canvas.pixels], [...c.composite()!.pixels]);
  // A surface placed off the origin: its damage lands where it shows, clipped to the output.
  c.create(2, 16, 16);
  c.place(2, 56, 40);
  c.present();
  c.fill(2, [7, 7, 7], [[4, 4, 12, 12]]);
  c.present();
  assert.deepEqual(canvas.puts.at(-1), [60, 44, 4, 4]);
  assert.deepEqual([...canvas.pixels], [...c.composite()!.pixels]);
  assert.equal(canvas.resizes, 2, 'the canvas is sized once');
});

test('a new layout, a cleared canvas and an epoch present the whole output again', () => {
  const { canvas, c } = setUp();
  c.output(8, 8);
  c.create(1, 8, 8);
  c.place(1, 0, 0);
  c.fill(1, [5, 6, 7], [[0, 0, 8, 8]]);
  c.present();
  c.clear();
  assert.deepEqual(at(canvas.pixels, 8, 3, 3), [0, 0, 0, 255]);
  c.present();
  assert.deepEqual(canvas.puts.at(-1), [0, 0, 8, 8]);
  assert.deepEqual(at(canvas.pixels, 8, 3, 3), [5, 6, 7, 255]);
  // A Layout of another size: the canvas takes it at the present, black where no surface is.
  c.output(12, 8);
  c.present();
  assert.deepEqual([canvas.width, canvas.height], [12, 8]);
  assert.deepEqual(at(canvas.pixels, 12, 3, 3), [5, 6, 7, 255]);
  assert.deepEqual(at(canvas.pixels, 12, 10, 3), [0, 0, 0, 255]);
  c.reset();
  assert.equal(c.composite(), null);
  c.output(12, 8);
  c.present();
  assert.deepEqual(at(canvas.pixels, 12, 3, 3), [0, 0, 0, 255]);
});

test("an H.264 picture's region rects go to the same place on the surface, clipped to both", () => {
  const picture = noise(8, 8, 4);
  const reads: number[][] = [];
  const frame = { displayWidth: 8, displayHeight: 8 } as VideoFrame;
  const { c } = setUp((f, [x, y, w, h]) => {
    assert.equal(f, frame);
    reads.push([x, y, w, h]);
    const out = new Uint8ClampedArray(w * h * 4);
    for (let row = 0; row < h; row++) out.set(picture.subarray(((y + row) * 8 + x) * 4, ((y + row) * 8 + x + w) * 4), row * w * 4);
    return out;
  });
  c.output(6, 6);
  c.create(1, 6, 6);
  c.place(1, 0, 0);
  // The second rect reaches past the surface, the third is empty once clipped.
  c.drawVideo(1, frame, [[0, 0, 2, 2], [4, 3, 8, 8], [6, 0, 8, 2]]);
  assert.deepEqual(reads, [[0, 0, 2, 2], [4, 3, 2, 3]]);
  const got = c.composite()!.pixels;
  for (let y = 0; y < 6; y++) {
    for (let x = 0; x < 6; x++) {
      const inside = (x < 2 && y < 2) || (x >= 4 && y >= 3);
      assert.deepEqual(at(got, 6, x, y), inside ? at(picture, 8, x, y) : [0, 0, 0, 255], `${x},${y}`);
    }
  }
});

test('there is no context to lose', () => {
  const { c } = setUp();
  c.loseContext();
  assert.equal(c.recover(), true);
  assert.equal(c.renderer, 'test');
});
