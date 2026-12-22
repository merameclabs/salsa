import assert from 'node:assert/strict';
import { test } from 'node:test';
import { zstdCompressSync, constants } from 'node:zlib';

import { CheckpointCache, CheckpointError, readCheckpoint } from './checkpoint.ts';

/** A tile's zstd frame, stating its content size (as libzstd's bulk API writes it). */
function zstd(bytes: Uint8Array): Uint8Array {
  return new Uint8Array(zstdCompressSync(bytes, { params: { [constants.ZSTD_c_contentSizeFlag]: 1 } }));
}

/** A solid tile of `w` × `h` in `rgb`. */
function solid(w: number, h: number, rgb: [number, number, number]): Uint8Array {
  const out = new Uint8Array(w * h * 4);
  for (let i = 0; i < w * h; i++) out.set([...rgb, 255], i * 4);
  return out;
}

/** One part's payload (crates/salsa-rec/src/checkpoint.rs). */
function part(form: number, seq: number, n: number, last: boolean, w: number, h: number, blobs: Uint8Array[], tiles: Array<[number, number]>): Uint8Array {
  const size = 16 + 2 + blobs.reduce((s, b) => s + 4 + b.length, 0) + 2 + 4 * tiles.length;
  const out = new Uint8Array(size);
  const v = new DataView(out.buffer);
  out[0] = form;
  v.setUint32(1, 7);
  v.setUint32(5, seq);
  v.setUint16(9, n);
  out[11] = last ? 1 : 0;
  v.setUint16(12, w);
  v.setUint16(14, h);
  let at = 16;
  v.setUint16(at, blobs.length);
  at += 2;
  for (const b of blobs) {
    v.setUint32(at, b.length);
    out.set(b, at + 4);
    at += 4 + b.length;
  }
  v.setUint16(at, tiles.length);
  at += 2;
  for (const [t, b] of tiles) {
    v.setUint16(at, t);
    v.setUint16(at + 2, b);
    at += 4;
  }
  return out;
}

/** A checkpoint's body: its head, its parts as records, the end marker. */
function body(head: object, parts: Uint8Array[]): Uint8Array {
  const json = new TextEncoder().encode(JSON.stringify(head));
  const chunks: Uint8Array[] = [];
  const n = new Uint8Array(4);
  new DataView(n.buffer).setUint32(0, json.length);
  chunks.push(n, json);
  for (const p of parts) {
    const h = new Uint8Array(13);
    const v = new DataView(h.buffer);
    v.setUint32(4, 1000);
    h[8] = 37;
    v.setUint32(9, p.length);
    chunks.push(h, p);
  }
  chunks.push(new Uint8Array(13));
  const out = new Uint8Array(chunks.reduce((s, c) => s + c.length, 0));
  let at = 0;
  for (const c of chunks) {
    out.set(c, at);
    at += c.length;
  }
  return out;
}

const pixel = (img: { width: number; data: Uint8ClampedArray }, x: number, y: number) => [...img.data.subarray((y * img.width + x) * 4, (y * img.width + x) * 4 + 4)];

test('a checkpoint is drawn from its key, two parts with a shared blob, and a delta over it', () => {
  // 100 × 70: a 2 × 2 grid, the last column 36 wide, the last row 6 high.
  const red = zstd(solid(64, 64, [200, 0, 0]));
  const edge = zstd(solid(36, 64, [0, 200, 0]));
  const low = zstd(solid(64, 6, [0, 0, 200]));
  const corner = zstd(solid(36, 6, [9, 9, 9]));
  const key0 = part(1, 0, 0, false, 100, 70, [red, edge], [[0, 0], [1, 1]]);
  // The second part names its own blobs after the first's: 2 and 3.
  const key1 = part(1, 0, 1, true, 100, 70, [low, corner], [[2, 2], [3, 3]]);
  const head = { format: 1, recording: 's-1', at_ms: 9000, t_ms: 6000, width: 100, height: 70 };
  const got = readCheckpoint(body(head, [key0, key1]));
  assert.equal(got.tMs, 6000);
  assert.equal(got.atMs, 9000);
  assert.ok(got.tMs !== null);
  assert.deepEqual(pixel(got.image, 0, 0), [200, 0, 0, 255]);
  assert.deepEqual(pixel(got.image, 99, 0), [0, 200, 0, 255]);
  assert.deepEqual(pixel(got.image, 0, 69), [0, 0, 200, 255]);
  assert.deepEqual(pixel(got.image, 99, 69), [9, 9, 9, 255]);
  // A delta: tile 0 now the corner's green, drawn over the key.
  const delta = part(2, 1, 0, true, 100, 70, [zstd(solid(64, 64, [0, 250, 0]))], [[0, 0]]);
  const after = readCheckpoint(body(head, [key0, key1, delta]));
  assert.ok(after.tMs !== null);
  assert.deepEqual(pixel(after.image, 10, 10), [0, 250, 0, 255]);
  assert.deepEqual(pixel(after.image, 99, 69), [9, 9, 9, 255]);
});

test('no checkpoint, and a body that breaks the layout', () => {
  const none = readCheckpoint(body({ format: 1, recording: 's-1', at_ms: 5, t_ms: null, width: null, height: null }, []));
  assert.deepEqual(none, { tMs: null, atMs: 5 });
  const head = { format: 1, recording: 's-1', at_ms: 9000, t_ms: 6000, width: 64, height: 64 };
  const tile = zstd(solid(64, 64, [1, 2, 3]));
  for (const parts of [
    // A delta with no key.
    [part(2, 0, 0, true, 64, 64, [tile], [[0, 0]])],
    // A tile off the grid, and a blob it lacks.
    [part(1, 0, 0, true, 64, 64, [tile], [[1, 0]])],
    [part(1, 0, 0, true, 64, 64, [tile], [[0, 1]])],
    // A blob that isn't its tile's size.
    [part(1, 0, 0, true, 64, 64, [zstd(solid(64, 63, [1, 2, 3]))], [[0, 0]])],
    // Another size.
    [part(1, 0, 0, true, 65, 64, [tile], [[0, 0]])],
  ]) {
    assert.throws(() => readCheckpoint(body(head, parts)), CheckpointError);
  }
  const good = body(head, [part(1, 0, 0, true, 64, 64, [tile], [[0, 0]])]);
  assert.throws(() => readCheckpoint(good.subarray(0, good.length - 1)), CheckpointError);
  assert.throws(() => readCheckpoint(new Uint8Array([0, 0, 0, 2, 0x7b, 0x7d])), CheckpointError);
});

test('the cache holds an answer from its checkpoint to the time it was asked for', () => {
  const cache = new CheckpointCache(2);
  const image = { width: 1, height: 1, data: new Uint8ClampedArray(4) };
  cache.keep({ tMs: 5000, atMs: 7000, image });
  assert.equal(cache.get(4999), undefined);
  assert.equal(cache.get(6000)?.tMs, 5000);
  assert.equal(cache.get(7001), undefined);
  // The same checkpoint asked for later holds to then.
  cache.keep({ tMs: 5000, atMs: 9000, image });
  assert.equal(cache.get(8000)?.tMs, 5000);
  cache.keep({ tMs: null, atMs: 400 });
  assert.equal(cache.get(100)?.tMs, null);
  // Past its size, the least recently used goes.
  cache.keep({ tMs: 20_000, atMs: 21_000, image });
  assert.equal(cache.get(8000), undefined);
  assert.equal(cache.get(100)?.tMs, null);
});
