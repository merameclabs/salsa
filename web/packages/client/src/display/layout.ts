// The layout model: a passthrough attachment's layout epochs. It enforces
// display rules 1–7 (rule 8's H.264 streams are h264.ts's) (crates/salsa-proto/README.md §6b) exactly as salsa frame's model states them,
// with the same rule numbers and in the same order, before anything is drawn, and turns each
// message into compositor operations, which the display worker applies in message order. It is
// pure, with no DOM, so it runs under `node --test`.
//
// It keeps only what the rules need: the surfaces' sizes and places, the placement order, the
// cache's slot sizes and bytes, and the open frame. The pixels are the compositor's; the payloads
// are the decoders' (rule 6 is checked where a payload decodes, except what its size alone tells).

import {
  CODEC_ALPHA,
  CODEC_AVC420,
  CODEC_AVC444,
  CODEC_AVC444V2,
  CODEC_CLEARCODEC,
  CODEC_PLANAR,
  CODEC_PROGRESSIVE,
  CODEC_UNCOMPRESSED,
  CODEC_ZSTD_RAW,
  type DisplayMessage,
} from '../swp/display.ts';
import { DisplayError } from './model.ts';

/** A layout epoch's budgets (README §6b): surfaces, and their summed pixels. */
export const MAX_SURFACES = 256;
export const MAX_SURFACE_PIXELS = 8192 * 4096;
/** The cache's budget, in bytes of RGBA (rule 7). */
export const MAX_CACHE_BYTES = 104_857_600;

export type Rect = [number, number, number, number];

/** What the compositor does, in message order. Rects are (x, y, width, height). */
export type Op =
  /** An `Epoch`: everything goes, the GL surfaces, the cache and the codecs' state. */
  | { type: 'epoch' }
  /** The output's size (a `Layout`): made, or resized, black. The surfaces stay. */
  | { type: 'output'; width: number; height: number }
  | { type: 'create'; surface: number; width: number; height: number }
  | { type: 'delete'; surface: number }
  /** Places a surface's top left at (x, y) of the output, on top of the others. */
  | { type: 'place'; surface: number; x: number; y: number }
  | { type: 'fill'; surface: number; color: [number, number, number]; rects: Rect[] }
  /** `rect` of `source`, as it was before the message, to each point of `destination`. */
  | { type: 'copy'; source: number; rect: Rect; destination: number; points: [number, number][] }
  | { type: 'store'; surface: number; slot: number; rect: Rect }
  | { type: 'paste'; slot: number; surface: number; points: [number, number][] }
  | { type: 'evict'; slot: number }
  /** A codec payload for `rect` of `surface`, which is `size`; the decoders check it (rule 6). */
  | {
      type: 'codec';
      surface: number;
      codec: number;
      rect: Rect;
      size: [number, number];
      payload: Uint8Array;
    }
  | { type: 'frameBegin'; frame: number }
  /** The frame is done: the output is composed and presented once. */
  | { type: 'frameEnd'; frame: number };

interface SurfaceState {
  width: number;
  height: number;
  /** Where it is placed, and when (the one placed last shows on top). */
  place: [number, number, number] | null;
}

export class LayoutModel {
  #lastEpoch = 0;
  #lastFrame = 0;
  /** The epoch's output, once its `Layout` came. */
  #output: [number, number] | null = null;
  #surfaces = new Map<number, SurfaceState>();
  #pixels = 0;
  #placed = 0;
  /** The cache's bitmaps' sizes by slot, and their summed bytes. */
  #cache = new Map<number, [number, number]>();
  #cacheBytes = 0;
  #open: number | null = null;

  /** Whether a frame is open: between its `FrameBegin` and its `FrameEnd`. */
  get frameOpen(): boolean {
    return this.#open !== null;
  }

  /** The output's size, once the epoch's `Layout` came. */
  get output(): [number, number] | null {
    return this.#output;
  }

  /** A surface's size, if it exists. */
  surfaceSize(id: number): [number, number] | null {
    const s = this.#surfaces.get(id);
    return s === undefined ? null : [s.width, s.height];
  }

  /** The placed surfaces, bottom to top: id and place. */
  placed(): [number, number, number][] {
    return [...this.#surfaces.entries()]
      .filter(([, s]) => s.place !== null)
      .sort((a, b) => a[1].place![2] - b[1].place![2])
      .map(([id, s]) => [id, s.place![0], s.place![1]]);
  }

  /** The cache's filled slots and their bytes. */
  get cache(): [number, number] {
    return [this.#cache.size, this.#cacheBytes];
  }

  /** A new attachment: its first message must be an `Epoch`. */
  begin(): void {
    this.#lastEpoch = 0;
    this.#lastFrame = 0;
    this.#reset();
  }

  #reset(): void {
    this.#output = null;
    this.#surfaces.clear();
    this.#pixels = 0;
    this.#placed = 0;
    this.#cache.clear();
    this.#cacheBytes = 0;
    this.#open = null;
  }

  /** Applies one message: its compositor operations. Throws a `DisplayError` for a message that
   * breaks a rule, before it changes anything. */
  apply(m: DisplayMessage): Op[] {
    if (this.#lastEpoch === 0 && m.type !== 'Epoch') {
      throw new DisplayError(1, `a ${m.type} before the first Epoch`);
    }
    switch (m.type) {
      case 'Epoch':
        if (m.epoch <= this.#lastEpoch) throw new DisplayError(1, `epoch ${m.epoch} after ${this.#lastEpoch}`);
        if (this.#open !== null) throw new DisplayError(3, 'an Epoch inside a frame');
        this.#lastEpoch = m.epoch;
        this.#reset();
        return [{ type: 'epoch' }];
      case 'Layout':
        if (this.#open !== null) throw new DisplayError(3, 'a Layout inside a frame');
        this.#output = [m.width, m.height];
        return [{ type: 'output', width: m.width, height: m.height }];
      case 'CreateSurface': {
        this.#layout('CreateSurface');
        if (this.#surfaces.has(m.surface)) {
          throw new DisplayError(2, `a CreateSurface for surface ${m.surface}, which exists`);
        }
        const area = m.width * m.height;
        if (this.#surfaces.size >= MAX_SURFACES || this.#pixels + area > MAX_SURFACE_PIXELS) {
          throw new DisplayError(
            2,
            `a ${m.width}x${m.height} surface beyond the budgets: ${this.#surfaces.size} surfaces of ${this.#pixels} pixels`,
          );
        }
        this.#pixels += area;
        this.#surfaces.set(m.surface, { width: m.width, height: m.height, place: null });
        return [{ type: 'create', surface: m.surface, width: m.width, height: m.height }];
      }
      case 'DeleteSurface': {
        this.#layout('DeleteSurface');
        const s = this.#surfaces.get(m.surface);
        if (s === undefined) throw missing('DeleteSurface', m.surface);
        this.#surfaces.delete(m.surface);
        this.#pixels -= s.width * s.height;
        return [{ type: 'delete', surface: m.surface }];
      }
      case 'MapSurfaceToOutput': {
        this.#layout('MapSurfaceToOutput');
        const s = this.#surfaces.get(m.surface);
        if (s === undefined) throw missing('MapSurfaceToOutput', m.surface);
        this.#placed += 1;
        s.place = [m.x, m.y, this.#placed];
        return [{ type: 'place', surface: m.surface, x: m.x, y: m.y }];
      }
      case 'FrameBegin':
        if (this.#open !== null) throw new DisplayError(4, 'a FrameBegin inside a frame');
        if (m.frame <= this.#lastFrame) throw new DisplayError(4, `frame ${m.frame} after ${this.#lastFrame}`);
        this.#open = m.frame;
        this.#lastFrame = m.frame;
        return [{ type: 'frameBegin', frame: m.frame }];
      case 'FrameEnd':
        if (this.#open !== m.frame) throw new DisplayError(4, `FrameEnd ${m.frame} for frame ${this.#open}`);
        if (this.#output === null) throw new DisplayError(5, 'a frame with no output');
        this.#open = null;
        return [{ type: 'frameEnd', frame: m.frame }];
      case 'Codec':
        return [this.#codec(m.surface, m.codec, [m.x, m.y, m.width, m.height], m.payload)];
      case 'SolidFill': {
        this.#layout('SolidFill');
        const s = this.#drawing(m.surface, 'SolidFill');
        const rects = fours(m.rects);
        for (const r of rects) within(s, r, 'fill');
        const color: [number, number, number] = [m.color[0]!, m.color[1]!, m.color[2]!];
        return [{ type: 'fill', surface: m.surface, color, rects }];
      }
      case 'SurfaceToCache': {
        this.#layout('SurfaceToCache');
        const s = this.#surfaces.get(m.surface);
        if (s === undefined) throw missing('SurfaceToCache', m.surface);
        within(s, m.rect, 'cache store');
        const [, , width, height] = m.rect;
        const bytes = width * height * 4;
        // The slot's old bitmap is gone before the new one is counted.
        const old = this.#cache.get(m.slot);
        const oldBytes = old === undefined ? 0 : old[0] * old[1] * 4;
        if (this.#cacheBytes - oldBytes + bytes > MAX_CACHE_BYTES) {
          throw new DisplayError(
            7,
            `a ${width}x${height} bitmap for slot ${m.slot} beyond the cache's budget: ${this.#cache.size} slots of ${this.#cacheBytes} bytes`,
          );
        }
        this.#cacheBytes = this.#cacheBytes - oldBytes + bytes;
        this.#cache.set(m.slot, [width, height]);
        return [{ type: 'store', surface: m.surface, slot: m.slot, rect: m.rect }];
      }
      case 'CacheToSurface': {
        this.#layout('CacheToSurface');
        const s = this.#drawing(m.surface, 'CacheToSurface');
        const bitmap = this.#cache.get(m.slot);
        if (bitmap === undefined) throw new DisplayError(5, `a CacheToSurface from slot ${m.slot}, which is empty`);
        const points = pairs(m.points);
        for (const [x, y] of points) within(s, [x, y, bitmap[0], bitmap[1]], 'paste');
        return [{ type: 'paste', slot: m.slot, surface: m.surface, points }];
      }
      case 'Packed':
        // The display worker unpacks the stream before the rules (README §6b).
        throw new DisplayError(2, 'a Packed message, which comes unpacked here');
      case 'CodecPart':
        // The display worker joins each Codec's parts to it before the rules (rule 9).
        throw new DisplayError(9, 'a CodecPart, which comes joined here');
      case 'EvictCache': {
        this.#layout('EvictCache');
        const old = this.#cache.get(m.slot);
        if (old === undefined) throw new DisplayError(5, `an EvictCache for slot ${m.slot}, which is empty`);
        this.#cache.delete(m.slot);
        this.#cacheBytes -= old[0] * old[1] * 4;
        return [{ type: 'evict', slot: m.slot }];
      }
      case 'SurfaceToSurface': {
        const src = this.#drawing(m.source, 'SurfaceToSurface');
        const dst = this.#drawing(m.destination, 'SurfaceToSurface');
        const [sx, sy, w, h] = m.rect;
        if (sx + w > src.width || sy + h > src.height) {
          throw new DisplayError(5, `a source rect at (${sx}, ${sy}) outside its surface`);
        }
        const points = pairs(m.points);
        for (const [x, y] of points) {
          if (x + w > dst.width || y + h > dst.height) {
            throw new DisplayError(5, `a copy to (${x}, ${y}) outside its surface`);
          }
        }
        return [{ type: 'copy', source: m.source, rect: m.rect, destination: m.destination, points }];
      }
    }
  }

  #codec(id: number, codec: number, rect: Rect, payload: Uint8Array): Op {
    const s = this.#drawing(id, 'Codec');
    within(s, rect, 'rect');
    const [x, y, w, h] = rect;
    switch (codec) {
      case CODEC_ZSTD_RAW:
      case CODEC_PLANAR:
      case CODEC_CLEARCODEC:
      case CODEC_ALPHA:
      // Rule 6's structure and rule 8 are checked as the message arrives (passthrough.ts).
      case CODEC_AVC420:
      case CODEC_AVC444:
      case CODEC_AVC444V2:
        break;
      case CODEC_UNCOMPRESSED:
        if (payload.length !== w * h * 4) {
          throw new DisplayError(6, `an uncompressed payload of ${payload.length} bytes for ${w}x${h}`);
        }
        break;
      case CODEC_PROGRESSIVE:
        if (x !== 0 || y !== 0 || w !== s.width || h !== s.height) {
          throw new DisplayError(
            6,
            `a progressive rect of ${w}x${h} at (${x}, ${y}), not its whole ${s.width}x${s.height} surface`,
          );
        }
        break;
      default:
        throw new DisplayError(5, `codec ${codec}`);
    }
    return { type: 'codec', surface: id, codec, rect, size: [s.width, s.height], payload };
  }

  /** Rule 2: the epoch is a layout epoch. */
  #layout(what: string): void {
    if (this.#output === null) throw new DisplayError(2, `a ${what} before the epoch's Layout`);
  }

  /** The surface `id` names, inside a frame (rules 3 and 5). */
  #drawing(id: number, what: string): SurfaceState {
    if (this.#open === null) throw new DisplayError(3, `a ${what} outside a frame`);
    const s = this.#surfaces.get(id);
    if (s === undefined) throw missing(what, id);
    return s;
  }
}

function missing(what: string, id: number): DisplayError {
  return new DisplayError(5, `a ${what} on surface ${id}, which doesn't exist`);
}

/** Rule 5: the rect (x, y, width, height) lies within the surface. */
function within(s: { width: number; height: number }, [x, y, w, h]: Rect, what: string): void {
  if (x + w > s.width || y + h > s.height) {
    throw new DisplayError(5, `a ${w}x${h} ${what} at (${x}, ${y}) outside its ${s.width}x${s.height} surface`);
  }
}

function fours(values: number[]): Rect[] {
  const out: Rect[] = [];
  for (let i = 0; i + 3 < values.length; i += 4) out.push([values[i]!, values[i + 1]!, values[i + 2]!, values[i + 3]!]);
  return out;
}

function pairs(values: number[]): [number, number][] {
  const out: [number, number][] = [];
  for (let i = 0; i + 1 < values.length; i += 2) out.push([values[i]!, values[i + 1]!]);
  return out;
}
