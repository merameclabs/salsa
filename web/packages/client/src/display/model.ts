// The display model: it applies a desktop's display stream to its
// surface, enforcing every display rule before it draws, and says when and what to present. It
// is pure, with no DOM, so it runs under `node --test`; the display worker (worker.ts) draws what
// it presents onto the canvas.
//
// - The surface is RGBA bytes, a `Uint8ClampedArray` the worker wraps in an `ImageData`.
// - A zstd-raw payload is decompressed into exactly its rect's size (zstd.ts). A jpeg payload
//   (Tight's JPEG, a passthrough primary's on a LAN) comes decoded with its message: the display
//   worker decodes it (jpeg.ts) and holds the messages after it until then.
// - At `FrameEnd` the frame is presented: the bounding box of its rects, once.
// - After an `Epoch` the canvas keeps its picture until the new epoch's first `FrameEnd`; that
//   present takes the surface's size and is the whole surface.
// - `SurfaceToSurface` copies as if through a temporary buffer, so overlapping rects come out
//   right.

import { CODEC_JPEG, CODEC_ZSTD_RAW, type DisplayMessage } from '../swp/display.ts';
import { decompressExact } from './zstd.ts';

/** A message broke display rule `rule` (README §6b): the connection closes with 4000. */
export class DisplayError extends Error {
  readonly rule: number;

  constructor(rule: number, detail: string) {
    super(`rule ${rule}: ${detail}`);
    this.rule = rule;
  }
}

/** What a `FrameEnd` presents: `rect` (x, y, width, height) of the surface, which is `size`;
 * `whole` when the canvas takes the surface's size first. */
export interface Present {
  frame: number;
  whole: boolean;
  rect: [number, number, number, number];
  size: [number, number];
}

export interface Surface {
  id: number;
  width: number;
  height: number;
  pixels: Uint8ClampedArray;
}

export class DisplayModel {
  #lastEpoch = 0;
  #lastFrame = 0;
  #surface: Surface | null = null;
  /** The frame open, if any. */
  #open: number | null = null;
  /** The open frame's changed area: x0, y0, x1, y1. */
  #dirty: [number, number, number, number] | null = null;
  /** The epoch's surface hasn't been presented yet. */
  #fresh = false;

  get surface(): Surface | null {
    return this.#surface;
  }

  /** A new attachment (`Opened`, `Joined`, `Resumed`): its first message must be an `Epoch`. The
   * canvas keeps its picture meanwhile. */
  begin(): void {
    this.#lastEpoch = 0;
    this.#lastFrame = 0;
    this.#surface = null;
    this.#open = null;
    this.#dirty = null;
    this.#fresh = false;
  }

  /** Applies one message; what to present at a `FrameEnd`. Throws a `DisplayError` for a message
   * that breaks a rule, before it changes anything. A jpeg `Codec` comes with its pixels, `decoded`
   * (RGBA, its rect's size). */
  apply(m: DisplayMessage, decoded?: Uint8ClampedArray): Present | null {
    if (this.#lastEpoch === 0 && m.type !== 'Epoch') {
      throw new DisplayError(1, `a ${m.type} before the first Epoch`);
    }
    switch (m.type) {
      case 'Epoch':
        if (m.epoch <= this.#lastEpoch) throw new DisplayError(1, `epoch ${m.epoch} after ${this.#lastEpoch}`);
        if (this.#open !== null) throw new DisplayError(3, 'an Epoch inside a frame');
        this.#lastEpoch = m.epoch;
        this.#surface = null;
        this.#fresh = true;
        return null;
      case 'CreateSurface': {
        if (this.#open !== null) throw new DisplayError(3, 'a CreateSurface inside a frame');
        if (this.#surface !== null) throw new DisplayError(2, 'a second surface in one epoch');
        const pixels = new Uint8ClampedArray(m.width * m.height * 4);
        // Opaque black.
        for (let i = 3; i < pixels.length; i += 4) pixels[i] = 255;
        this.#surface = { id: m.surface, width: m.width, height: m.height, pixels };
        return null;
      }
      case 'FrameBegin':
        if (this.#open !== null) throw new DisplayError(4, 'a FrameBegin inside a frame');
        if (m.frame <= this.#lastFrame) throw new DisplayError(4, `frame ${m.frame} after ${this.#lastFrame}`);
        this.#open = m.frame;
        this.#lastFrame = m.frame;
        this.#dirty = null;
        return null;
      case 'FrameEnd':
        return this.#frameEnd(m.frame);
      case 'Codec':
        this.#codec(m.surface, m.codec, m.x, m.y, m.width, m.height, m.payload, decoded);
        return null;
      case 'SurfaceToSurface':
        this.#copy(m.source, m.rect, m.destination, m.points);
        return null;
      case 'Layout':
      case 'DeleteSurface':
      case 'MapSurfaceToOutput':
      case 'SolidFill':
      case 'SurfaceToCache':
      case 'CacheToSurface':
      case 'EvictCache':
        // Layout epochs are RDP's, which reach browsers only as V: on the rects path
        // every epoch is single-surface, and fills and the cache belong to layout
        // epochs.
        throw new DisplayError(2, `a ${m.type} in a single-surface epoch`);
      case 'Packed':
        // The display worker unpacks the stream before the rules (README §6b).
        throw new DisplayError(2, 'a Packed message, which comes unpacked here');
      case 'CodecPart':
        // The display worker joins each Codec's parts to it before the rules (rule 9).
        throw new DisplayError(9, 'a CodecPart, which comes joined here');
    }
  }

  #frameEnd(frame: number): Present {
    if (this.#open !== frame) throw new DisplayError(4, `FrameEnd ${frame} for frame ${this.#open}`);
    this.#open = null;
    const s = this.#surface;
    if (s === null) throw new DisplayError(5, 'a frame with no surface');
    const whole = this.#fresh;
    this.#fresh = false;
    const d = this.#dirty ?? [0, 0, 0, 0];
    this.#dirty = null;
    const rect: [number, number, number, number] = whole
      ? [0, 0, s.width, s.height]
      : [d[0], d[1], d[2] - d[0], d[3] - d[1]];
    return { frame, whole, rect, size: [s.width, s.height] };
  }

  /** The epoch's surface, if `id` names it, inside a frame. */
  #drawing(id: number, what: string): Surface {
    if (this.#open === null) throw new DisplayError(3, `a ${what} outside a frame`);
    const s = this.#surface;
    if (s === null || s.id !== id) throw new DisplayError(5, `a ${what} on surface ${id}, which doesn't exist`);
    return s;
  }

  #touch(x: number, y: number, w: number, h: number): void {
    const d = this.#dirty;
    this.#dirty =
      d === null
        ? [x, y, x + w, y + h]
        : [Math.min(d[0], x), Math.min(d[1], y), Math.max(d[2], x + w), Math.max(d[3], y + h)];
  }

  #codec(
    id: number,
    codec: number,
    x: number,
    y: number,
    w: number,
    h: number,
    payload: Uint8Array,
    decoded: Uint8ClampedArray | undefined,
  ): void {
    const s = this.#drawing(id, 'Codec');
    if (x + w > s.width || y + h > s.height) {
      throw new DisplayError(5, `a ${w}x${h} rect at (${x}, ${y}) outside its ${s.width}x${s.height} surface`);
    }
    let pixels: Uint8Array | Uint8ClampedArray | null;
    if (codec === CODEC_ZSTD_RAW) {
      pixels = decompressExact(payload, w * h * 4);
    } else if (codec === CODEC_JPEG && decoded !== undefined) {
      pixels = decoded.length === w * h * 4 ? decoded : null;
    } else {
      throw new DisplayError(5, `codec ${codec}`);
    }
    if (pixels === null) throw new DisplayError(6, `a payload that isn't ${w * h * 4} bytes of pixels`);
    const row = w * 4;
    for (let r = 0; r < h; r++) {
      s.pixels.set(pixels.subarray(r * row, (r + 1) * row), ((y + r) * s.width + x) * 4);
    }
    this.#touch(x, y, w, h);
  }

  #copy(
    source: number,
    rect: [number, number, number, number],
    destination: number,
    points: number[],
  ): void {
    const src = this.#drawing(source, 'SurfaceToSurface');
    const dst = this.#drawing(destination, 'SurfaceToSurface');
    const [sx, sy, w, h] = rect;
    if (sx + w > src.width || sy + h > src.height) {
      throw new DisplayError(5, `a source rect at (${sx}, ${sy}) outside its surface`);
    }
    for (let i = 0; i < points.length; i += 2) {
      if (points[i]! + w > dst.width || points[i + 1]! + h > dst.height) {
        throw new DisplayError(5, `a copy to (${points[i]}, ${points[i + 1]}) outside its surface`);
      }
    }
    // Through a temporary buffer: the source as it was before any of the copy.
    const row = w * 4;
    const copy = new Uint8ClampedArray(row * h);
    for (let r = 0; r < h; r++) {
      const at = ((sy + r) * src.width + sx) * 4;
      copy.set(src.pixels.subarray(at, at + row), r * row);
    }
    for (let i = 0; i < points.length; i += 2) {
      const [x, y] = [points[i]!, points[i + 1]!];
      for (let r = 0; r < h; r++) {
        dst.pixels.set(copy.subarray(r * row, (r + 1) * row), ((y + r) * dst.width + x) * 4);
      }
      this.#touch(x, y, w, h);
    }
  }
}

/** The surface's RGB bytes, rows top to bottom, without alpha: what a snapshot hashes. */
export function rgbBytes(s: { width: number; height: number; pixels: Uint8Array | Uint8ClampedArray }): Uint8Array {
  const out = new Uint8Array(s.width * s.height * 3);
  for (let i = 0, o = 0; i < s.pixels.length; i += 4, o += 3) {
    out[o] = s.pixels[i]!;
    out[o + 1] = s.pixels[i + 1]!;
    out[o + 2] = s.pixels[i + 2]!;
  }
  return out;
}
