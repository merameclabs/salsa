// The 2D compositor (display-and-media.md §8): what compositor.ts composes with WebGL2, composed
// in this worker's memory and shown with `putImageData`, for a browser whose WebGL is rendered in
// software (software-gl.ts). There every GL pass is CPU work in the GPU process, and each present
// costs a whole-canvas copy there; this one copies only what changed.
//
// - **Surfaces:** each surface, cache slot and the output is RGBA bytes, opaque black when made,
//   rows top to bottom.
// - **Operations:** the same ones, on bytes: codec pixels are copied in at their rect, a fill
//   writes its colour, copies, stores and pastes copy equal rects. A copy within a surface goes
//   through a scratch copy, so that it reads the rect as it was before.
// - **H.264:** a decoded `VideoFrame` is drawn on a scratch canvas and its region rects read back.
// - **Exactness:** whole pixels only, so the output equals salsa frame's, byte for byte, as the
//   WebGL2 compositor's does. Every pixel is opaque.
// - **Presenting:** each operation adds its rect to its surface's damage. A present composes the
//   damaged part of the output (black, then each placed surface in placement order, clipped) and
//   puts that part on the canvas; a new layout, or a canvas of a new size, presents all of it.
// - There is no context to lose.

import type { Composite, Presenter } from './compositor.ts';
import type { Rect } from './layout.ts';
import { TILE, type Tile } from './tiles.ts';

/** RGBA bytes, `width` × `height`, rows top to bottom. */
interface Bitmap {
  width: number;
  height: number;
  pixels: Uint8ClampedArray<ArrayBuffer>;
}

interface Placed extends Bitmap {
  /** Its top left on the output, and its placing's number: the one placed last shows on top. */
  place: [number, number, number] | null;
  /** What changed since the last present: left, top, right, bottom, or null for nothing. */
  damage: [number, number, number, number] | null;
}

/** The canvas and the context this compositor draws with: an `OffscreenCanvas`'s, or a test's. */
export interface Canvas2d {
  width: number;
  height: number;
  getContext(kind: '2d', options: { alpha: boolean }): Context2d | null;
}

export interface Context2d {
  fillStyle: string | CanvasGradient | CanvasPattern;
  fillRect(x: number, y: number, w: number, h: number): void;
  putImageData(image: ImageData, dx: number, dy: number, x: number, y: number, w: number, h: number): void;
}

/** A decoded picture's pixels: `rect` of `frame` (left, top, width, height) as RGBA bytes. */
export type ReadFrame = (frame: VideoFrame, rect: Rect) => Uint8ClampedArray;

/** Opaque black, `width` × `height`. */
function bitmap(width: number, height: number): Bitmap {
  const pixels = new Uint8ClampedArray(width * height * 4);
  new Uint32Array(pixels.buffer).fill(word(0, 0, 0));
  return { width, height, pixels };
}

/** An opaque pixel as the 32 bits its four bytes make on this machine. */
function word(r: number, g: number, b: number): number {
  return new Uint32Array(new Uint8Array([r, g, b, 255]).buffer)[0]!;
}

/** `w` × `h` at (`sx`, `sy`) of `from` to (`dx`, `dy`) of `to`, pixel for pixel: what lies outside
 * either is left out, as a framebuffer blit leaves it. Returns the rect written (left, top,
 * right, bottom), or null for none. */
function blit(
  from: Bitmap,
  sx: number,
  sy: number,
  w: number,
  h: number,
  to: Bitmap,
  dx: number,
  dy: number,
): [number, number, number, number] | null {
  // The offsets within the rect that both sides have.
  const x0 = Math.max(0, -sx, -dx);
  const y0 = Math.max(0, -sy, -dy);
  const x1 = Math.min(w, from.width - sx, to.width - dx);
  const y1 = Math.min(h, from.height - sy, to.height - dy);
  if (x1 <= x0 || y1 <= y0) return null;
  const n = (x1 - x0) * 4;
  for (let y = y0; y < y1; y++) {
    const s = ((sy + y) * from.width + sx + x0) * 4;
    to.pixels.set(from.pixels.subarray(s, s + n), ((dy + y) * to.width + dx + x0) * 4);
  }
  return [dx + x0, dy + y0, dx + x1, dy + y1];
}

export class Compositor2d implements Presenter {
  readonly #canvas: Canvas2d;
  readonly #context: Context2d;
  readonly #read: ReadFrame;
  readonly renderer: string;
  #surfaces = new Map<number, Placed>();
  #cache = new Map<number, Bitmap>();
  #output: Bitmap | null = null;
  #image: ImageData | null = null;
  #placed = 0;
  /** The next present draws the whole output: the layout changed, or the canvas was cleared. */
  #whole = true;

  private constructor(canvas: Canvas2d, context: Context2d, renderer: string, read: ReadFrame) {
    this.#canvas = canvas;
    this.#context = context;
    this.renderer = renderer;
    this.#read = read;
  }

  /** A compositor on `canvas`, which has no context yet; null where it gives no 2D one.
   * `renderer` is what the stats say draws: this compositor, and why. */
  static create(canvas: Canvas2d, renderer: string, read: ReadFrame = readFrame()): Compositor2d | null {
    let context: Context2d | null = null;
    try {
      context = canvas.getContext('2d', { alpha: false });
    } catch {
      context = null;
    }
    return context === null ? null : new Compositor2d(canvas, context, renderer, read);
  }

  /** Nothing to lose: always usable. */
  recover(): boolean {
    return true;
  }

  /** The test hook's `loseGl`: there is no WebGL context here. */
  loseContext(): void {}

  /** An `Epoch`: every surface goes. */
  reset(): void {
    this.#surfaces.clear();
    this.#cache.clear();
    this.#output = null;
    this.#image = null;
    this.#placed = 0;
    this.#whole = true;
  }

  /** The canvas, cleared to black at its size (the desktop player's `playBegin`). */
  clear(): void {
    this.#context.fillStyle = '#000';
    this.#context.fillRect(0, 0, this.#canvas.width, this.#canvas.height);
    this.#whole = true;
  }

  /** The output's size (a `Layout`): made again, black. The surfaces and the cache stay. */
  output(width: number, height: number): void {
    this.#output = bitmap(width, height);
    this.#image = null;
    this.#whole = true;
  }

  create(id: number, width: number, height: number): void {
    this.#surfaces.set(id, { ...bitmap(width, height), place: null, damage: null });
    this.#whole = true;
  }

  delete(id: number): void {
    if (this.#surfaces.delete(id)) this.#whole = true;
  }

  place(id: number, x: number, y: number): void {
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    s.place = [x, y, ++this.#placed];
    this.#whole = true;
  }

  fill(id: number, [r, g, b]: [number, number, number], rects: Rect[]): void {
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    const words = new Uint32Array(s.pixels.buffer);
    const color = word(r, g, b);
    for (const [x, y, w, h] of rects) {
      // Clipped to the surface, as a scissored clear is.
      const [x0, y0] = [Math.max(0, x), Math.max(0, y)];
      const [x1, y1] = [Math.min(s.width, x + w), Math.min(s.height, y + h)];
      if (x1 <= x0 || y1 <= y0) continue;
      for (let row = y0; row < y1; row++) words.fill(color, row * s.width + x0, row * s.width + x1);
      damaged(s, [x0, y0, x1, y1]);
    }
  }

  /** `rect` of `source`, as it was before, to each point of `destination`. */
  copy(source: number, [sx, sy, w, h]: Rect, destination: number, points: [number, number][]): void {
    const src = this.#surfaces.get(source);
    const dst = this.#surfaces.get(destination);
    if (src === undefined || dst === undefined) return;
    if (source === destination) {
      // What lies outside the surface isn't read, and so isn't written: the scratch copy is of
      // the part inside, at its place in the rect.
      const [x0, y0] = [Math.max(0, sx), Math.max(0, sy)];
      const [x1, y1] = [Math.min(src.width, sx + w), Math.min(src.height, sy + h)];
      if (x1 <= x0 || y1 <= y0) return;
      const scratch: Bitmap = { width: x1 - x0, height: y1 - y0, pixels: new Uint8ClampedArray((x1 - x0) * (y1 - y0) * 4) };
      blit(src, x0, y0, x1 - x0, y1 - y0, scratch, 0, 0);
      for (const [x, y] of points) {
        damaged(dst, blit(scratch, 0, 0, scratch.width, scratch.height, dst, x + (x0 - sx), y + (y0 - sy)));
      }
      return;
    }
    for (const [x, y] of points) damaged(dst, blit(src, sx, sy, w, h, dst, x, y));
  }

  store(id: number, slot: number, [x, y, w, h]: Rect): void {
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    const stored = bitmap(w, h);
    blit(s, x, y, w, h, stored, 0, 0);
    this.#cache.set(slot, stored);
  }

  paste(slot: number, id: number, points: [number, number][]): void {
    const stored = this.#cache.get(slot);
    const s = this.#surfaces.get(id);
    if (stored === undefined || s === undefined) return;
    for (const [x, y] of points) damaged(s, blit(stored, 0, 0, stored.width, stored.height, s, x, y));
  }

  evict(slot: number): void {
    this.#cache.delete(slot);
  }

  /** A codec's RGBA pixels for `rect` of surface `id`. */
  upload(id: number, [x, y, w, h]: Rect, pixels: Uint8Array | Uint8ClampedArray): void {
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    damaged(s, blit({ width: w, height: h, pixels: pixels as Uint8ClampedArray<ArrayBuffer> }, 0, 0, w, h, s, x, y));
  }

  /** Progressive tiles for surface `id`: each rect from its tile's pixels, at the same place. */
  uploadTiles(id: number, tiles: Tile[]): void {
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    for (const t of tiles) {
      const tile: Bitmap = { width: TILE, height: TILE, pixels: t.pixels as unknown as Uint8ClampedArray<ArrayBuffer> };
      const [tx, ty] = [t.x * TILE, t.y * TILE];
      for (const [x0, y0, x1, y1] of t.rects) {
        damaged(s, blit(tile, x0 - tx, y0 - ty, x1 - x0, y1 - y0, s, x0, y0));
      }
    }
  }

  /** An H.264 main view's picture for surface `id`: each region rect (left, top, right,
   * bottom) of the picture to the same place on the surface. The caller closes the frame. */
  drawVideo(id: number, frame: VideoFrame, rects: [number, number, number, number][]): void {
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    const [w, h] = [frame.displayWidth, frame.displayHeight];
    for (const [left, top, right, bottom] of rects) {
      const [x1, y1] = [Math.min(right, w, s.width), Math.min(bottom, h, s.height)];
      if (x1 <= left || y1 <= top) continue;
      const rect: Rect = [left, top, x1 - left, y1 - top];
      this.upload(id, rect, this.#read(frame, rect));
    }
  }

  /** Presents the frame: the canvas takes the output's size (only here, since setting it clears
   * it), and what changed since the last present is composed and put on it. */
  present(): void {
    const out = this.#output;
    if (out === null) return;
    if (this.#canvas.width !== out.width || this.#canvas.height !== out.height) {
      this.#canvas.width = out.width;
      this.#canvas.height = out.height;
      this.#whole = true;
    }
    let area: [number, number, number, number] | null = this.#whole ? [0, 0, out.width, out.height] : null;
    for (const s of this.#surfaces.values()) {
      const d = s.damage;
      s.damage = null;
      if (d === null || s.place === null || this.#whole) continue;
      const [x, y] = s.place;
      area = union(area, [d[0] + x, d[1] + y, d[2] + x, d[3] + y]);
    }
    this.#whole = false;
    if (area === null) return;
    const [x0, y0] = [Math.max(0, area[0]), Math.max(0, area[1])];
    const [x1, y1] = [Math.min(out.width, area[2]), Math.min(out.height, area[3])];
    if (x1 <= x0 || y1 <= y0) return;
    this.#compose(out, [x0, y0, x1, y1]);
    this.#image ??= new ImageData(out.pixels, out.width, out.height);
    this.#context.putImageData(this.#image, 0, 0, x0, y0, x1 - x0, y1 - y0);
  }

  /** The output, composed as `present` draws it: what the test hook hashes. */
  composite(): Composite | null {
    const out = this.#output;
    if (out === null) return null;
    const whole = bitmap(out.width, out.height);
    this.#compose(whole, [0, 0, out.width, out.height]);
    return { width: whole.width, height: whole.height, pixels: new Uint8Array(whole.pixels.buffer) };
  }

  /** Composes `area` (left, top, right, bottom) of the output onto `out`: black, then each placed
   * surface in placement order, clipped to it. Nothing under the last surface that covers the
   * area is drawn, since that surface hides it. */
  #compose(out: Bitmap, [x0, y0, x1, y1]: [number, number, number, number]): void {
    const order = [...this.#surfaces.values()]
      .filter((s) => s.place !== null)
      .sort((a, b) => a.place![2] - b.place![2]);
    const covering = order.findLastIndex((s) => {
      const [x, y] = s.place!;
      return x <= x0 && y <= y0 && x + s.width >= x1 && y + s.height >= y1;
    });
    if (covering < 0) {
      const words = new Uint32Array(out.pixels.buffer);
      const black = word(0, 0, 0);
      for (let row = y0; row < y1; row++) words.fill(black, row * out.width + x0, row * out.width + x1);
    }
    for (const s of order.slice(Math.max(0, covering))) {
      const [x, y] = s.place!;
      // The part of the area the surface has, from the surface at the same place.
      const [l, t] = [Math.max(x0, x), Math.max(y0, y)];
      const [r, b] = [Math.min(x1, x + s.width), Math.min(y1, y + s.height)];
      if (r > l && b > t) blit(s, l - x, t - y, r - l, b - t, out, l, t);
    }
  }
}

function union(
  a: [number, number, number, number] | null,
  b: [number, number, number, number],
): [number, number, number, number] {
  return a === null ? b : [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.max(a[2], b[2]), Math.max(a[3], b[3])];
}

/** Adds what a blit or a fill wrote to a surface's damage. */
function damaged(s: Placed, written: [number, number, number, number] | null): void {
  if (written !== null) s.damage = union(s.damage, written);
}

/** Reads a `VideoFrame`'s pixels through a scratch canvas, made at the first picture and again
 * when the picture's size changes; its colours are the frame's, as tagged. */
function readFrame(): ReadFrame {
  let scratch: OffscreenCanvas | null = null;
  let context: OffscreenCanvasRenderingContext2D | null = null;
  let drawn: VideoFrame | null = null;
  return (frame, [x, y, w, h]) => {
    const [fw, fh] = [frame.displayWidth, frame.displayHeight];
    if (scratch === null || scratch.width !== fw || scratch.height !== fh) {
      scratch = new OffscreenCanvas(fw, fh);
      context = scratch.getContext('2d', { alpha: false, willReadFrequently: true });
      drawn = null;
    }
    if (context === null) throw new Error('no 2D context to read a picture with');
    // Each frame is drawn once, whatever the number of its rects.
    if (drawn !== frame) {
      context.drawImage(frame, 0, 0);
      drawn = frame;
    }
    return context.getImageData(x, y, w, h).data;
  };
}
