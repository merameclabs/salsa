// A desktop recording's display checkpoint (`recording_checkpoint`): the newest snapshot of its
// picture at or before a time, which `salsa frame` took while the session ran, as zstd tiles
// deduplicated by tile hash (`crates/salsa-rec/src/checkpoint.rs` gives the parts' layout). The
// player draws one at once on a seek, over the desktop, until the records from the epoch before the
// target have drawn its exact picture; a host draws them as its seek bar's thumbnails. They aren't
// decoder restart points.
//
// The body is laid out as the records' (`records.ts`): a 4-byte length, a head (`{"format": 1,
// "recording", "at_ms", "t_ms", "width", "height"}`, the last three null with no checkpoint), the
// `checkpoint` records that draw it (its key's parts, then each delta's), and the end marker.
// Nothing is trusted that isn't checked: each tile's zstd frame must state exactly its tile's size
// (`decompressExact`), each tile is on the picture's grid, each blob one its checkpoint has. The
// display worker reads it (`readCheckpoint`), which has the zstd decoder already: the page's code
// takes only its types, its error and the cache.

import { decompressExact } from '../display/zstd.ts';
import { HEAD, MAX_RECORD } from '../records.ts';

/** The record kind of a checkpoint's part. */
export const CHECKPOINT_KIND = 37;
const KEY = 1;
const DELTA = 2;
const TILE = 64;
/** The largest picture a checkpoint draws: the display stream's largest surface. */
const MAX_SIDE = 8192;

/** A picture, RGBA, rows top to bottom: as an `ImageData`'s. */
export interface Rgba {
  readonly width: number;
  readonly height: number;
  readonly data: Uint8ClampedArray<ArrayBuffer>;
}

/** A checkpoint drawn: its time, and its picture. */
export interface CheckpointPicture {
  /** ms from the recording's start */
  readonly tMs: number;
  /** The time it was asked for: the checkpoint is the newest at or before it. */
  readonly atMs: number;
  readonly image: Rgba;
}

/** No checkpoint at or before `atMs`. */
export interface NoCheckpoint {
  readonly tMs: null;
  readonly atMs: number;
}

export class CheckpointError extends Error {}

const bad = (why: string) => new CheckpointError(`the checkpoint's body ${why}`);

/** Reads a checkpoint's body whole: its picture, or none. Throws `CheckpointError` for a body that
 * breaks its layout. */
export function readCheckpoint(body: Uint8Array): CheckpointPicture | NoCheckpoint {
  const view = new DataView(body.buffer, body.byteOffset, body.byteLength);
  if (body.length < 4) throw bad('is too short');
  const n = view.getUint32(0);
  if (n < 2 || 4 + n > body.length) throw bad('has no head');
  let head: Record<string, unknown>;
  try {
    head = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(body.subarray(4, 4 + n))) as Record<string, unknown>;
  } catch {
    throw bad("has a head that isn't JSON");
  }
  const int = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0;
  if (typeof head !== 'object' || head === null || head.format !== 1 || !int(head.at_ms)) throw bad("has a head that isn't a checkpoint's");
  const atMs = head.at_ms;
  // The records.
  const parts: Uint8Array[] = [];
  let at = 4 + n;
  for (;;) {
    if (body.length - at < HEAD) throw bad('ends before its end marker');
    const kind = body[at + 8]!;
    const len = view.getUint32(at + 9);
    if (kind === 0) {
      if (len !== 0 || at + HEAD !== body.length) throw bad('has bytes after its end marker');
      break;
    }
    if (kind !== CHECKPOINT_KIND || len > MAX_RECORD || body.length - at - HEAD < len) throw bad('has a record that is no checkpoint');
    parts.push(body.subarray(at + HEAD, at + HEAD + len));
    at += HEAD + len;
  }
  if (head.t_ms === null) {
    if (parts.length !== 0) throw bad('has records but no checkpoint');
    return { tMs: null, atMs };
  }
  if (!int(head.t_ms) || !int(head.width) || !int(head.height)) throw bad("has a head that isn't a checkpoint's");
  return { tMs: head.t_ms, atMs, image: draw(parts, head.width, head.height) };
}

/** One part, parsed. */
interface Part {
  form: number;
  part: number;
  width: number;
  height: number;
  blobs: Uint8Array[];
  tiles: Array<[number, number]>;
}

function parsePart(p: Uint8Array): Part {
  const view = new DataView(p.buffer, p.byteOffset, p.byteLength);
  if (p.length < 20) throw bad('has a part too short');
  const form = p[0]!;
  if (form !== KEY && form !== DELTA) throw bad(`has a part of form ${form}`);
  const part = view.getUint16(9);
  const width = view.getUint16(12);
  const height = view.getUint16(14);
  let at = 16;
  const need = (k: number) => {
    if (at + k > p.length) throw bad('has a part that ends early');
  };
  need(2);
  const n = view.getUint16(at);
  at += 2;
  const blobs: Uint8Array[] = [];
  for (let i = 0; i < n; i++) {
    need(4);
    const len = view.getUint32(at);
    at += 4;
    need(len);
    blobs.push(p.subarray(at, at + len));
    at += len;
  }
  need(2);
  const m = view.getUint16(at);
  at += 2;
  need(4 * m);
  const tiles: Array<[number, number]> = [];
  for (let i = 0; i < m; i++) {
    tiles.push([view.getUint16(at), view.getUint16(at + 2)]);
    at += 4;
  }
  if (at !== p.length) throw bad('has a part with stray bytes');
  return { form, part, width, height, blobs, tiles };
}

/** The picture the parts draw: a key's, then each delta's over it. */
function draw(parts: Uint8Array[], width: number, height: number): Rgba {
  if (width < 1 || height < 1 || width > MAX_SIDE || height > MAX_SIDE) throw bad(`has a ${width} × ${height} picture`);
  const rgba = new Uint8ClampedArray(width * height * 4);
  const cols = Math.ceil(width / TILE);
  const rows = Math.ceil(height / TILE);
  let keyed = false;
  let blobs: Uint8Array[] = [];
  // Each blob decompressed once, though many tiles name it.
  let decoded: Array<Uint8Array | undefined> = [];
  for (const bytes of parts) {
    const p = parsePart(bytes);
    if (p.width !== width || p.height !== height) throw bad('has a part of another size');
    if (p.part === 0) {
      blobs = [];
      decoded = [];
      if (p.form === KEY) keyed = true;
    }
    if (!keyed) throw bad('has a delta before its key');
    blobs.push(...p.blobs);
    for (const [tile, blob] of p.tiles) {
      if (tile >= cols * rows || blob >= blobs.length) throw bad('has a tile off its grid, or a blob it lacks');
      const x0 = (tile % cols) * TILE;
      const y0 = Math.floor(tile / cols) * TILE;
      const tw = Math.min(TILE, width - x0);
      const th = Math.min(TILE, height - y0);
      let pixels = decoded[blob];
      if (pixels === undefined) {
        const out = decompressExact(blobs[blob]!, tw * th * 4);
        if (out === null) throw bad("has a tile that isn't its size");
        pixels = out;
        decoded[blob] = out;
      } else if (pixels.length !== tw * th * 4) {
        throw bad("has a tile that isn't its size");
      }
      for (let y = 0; y < th; y++) {
        rgba.set(pixels.subarray(y * tw * 4, (y + 1) * tw * 4), ((y0 + y) * width + x0) * 4);
      }
    }
  }
  if (!keyed) throw bad('has no key');
  return { width, height, data: rgba };
}

/**
 * The checkpoints a player has read: each answer, kept for the times it holds for. An answer for
 * `atMs` that is the checkpoint at `tMs` holds for any time from `tMs` to `atMs` (no checkpoint is
 * newer than `tMs` before `atMs`), and one that is none for any time to `atMs`.
 */
export class CheckpointCache {
  readonly #max: number;
  #kept: Array<CheckpointPicture | NoCheckpoint> = [];

  constructor(max = 4) {
    this.#max = max;
  }

  /** The kept answer that holds for `ms`, if any. */
  get(ms: number): CheckpointPicture | NoCheckpoint | undefined {
    const i = this.#kept.findIndex((c) => (c.tMs ?? 0) <= ms && ms <= c.atMs);
    if (i < 0) return undefined;
    const [found] = this.#kept.splice(i, 1);
    this.#kept.push(found!);
    return found;
  }

  /** Keeps `answer`, the least recently used going past the most. */
  keep(answer: CheckpointPicture | NoCheckpoint): void {
    // The same checkpoint, asked for at another time: it holds to the later of the two.
    const same = this.#kept.find((c) => c.tMs === answer.tMs);
    const atMs = Math.max(answer.atMs, same?.atMs ?? 0);
    this.#kept = this.#kept.filter((c) => c !== same);
    this.#kept.push({ ...answer, atMs });
    while (this.#kept.length > this.#max) this.#kept.shift();
  }
}
