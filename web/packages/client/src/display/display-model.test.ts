import assert from 'node:assert/strict';
import { test } from 'node:test';
import { zstdCompressSync } from 'node:zlib';

import type { DisplayMessage } from '../swp/display.ts';
import { DisplayError, DisplayModel, rgbBytes } from './model.ts';
import { decompressExact, frameHeader } from './zstd.ts';

/** A zstd frame of `content` in raw blocks, with its content size: what any encoder may send. */
function rawFrame(content: Uint8Array): Uint8Array {
  const parts: number[] = [0x28, 0xb5, 0x2f, 0xfd, 0xa0];
  const size = content.length;
  parts.push(size & 0xff, (size >> 8) & 0xff, (size >> 16) & 0xff, (size >>> 24) & 0xff);
  const BLOCK = 128 * 1024;
  let pos = 0;
  do {
    const n = Math.min(BLOCK, size - pos);
    const last = pos + n >= size ? 1 : 0;
    const head = (n << 3) | last;
    parts.push(head & 0xff, (head >> 8) & 0xff, (head >> 16) & 0xff);
    for (let i = 0; i < n; i++) parts.push(content[pos + i]!);
    pos += n;
  } while (pos < size);
  return Uint8Array.from(parts);
}

/** `w` × `h` pixels all of one colour. */
function fill(w: number, h: number, rgb: [number, number, number]): Uint8Array {
  const p = new Uint8Array(w * h * 4);
  for (let i = 0; i < p.length; i += 4) p.set([...rgb, 255], i);
  return p;
}

function codec(x: number, y: number, w: number, h: number, pixels: Uint8Array, compress = rawFrame): DisplayMessage {
  return { type: 'Codec', surface: 1, codec: 1, x, y, width: w, height: h, payload: compress(pixels) };
}

const start: DisplayMessage[] = [
  { type: 'Epoch', epoch: 1, reason: 'start' },
  { type: 'CreateSurface', surface: 1, width: 8, height: 6 },
];

/** The surface's pixel at (x, y), as R, G, B, A. */
function at(m: DisplayModel, x: number, y: number): number[] {
  const s = m.surface!;
  return [...s.pixels.subarray((y * s.width + x) * 4, (y * s.width + x) * 4 + 4)];
}

function rule(fn: () => unknown): number {
  try {
    fn();
  } catch (e) {
    if (e instanceof DisplayError) return e.rule;
    throw e;
  }
  return 0;
}

test('tiles compose into the surface and present once per FrameEnd', () => {
  const m = new DisplayModel();
  for (const s of start) assert.equal(m.apply(s), null);
  // Opaque black before anything is drawn.
  assert.deepEqual(at(m, 7, 5), [0, 0, 0, 255]);
  assert.equal(m.apply({ type: 'FrameBegin', frame: 1 }), null);
  // Two tiles, one through node's own zstd encoder.
  assert.equal(m.apply(codec(0, 0, 4, 6, fill(4, 6, [255, 0, 0]))), null);
  const real = (p: Uint8Array) => new Uint8Array(zstdCompressSync(p));
  assert.equal(m.apply(codec(4, 0, 4, 6, fill(4, 6, [0, 0, 255]), real)), null);
  // The epoch's first frame is presented whole, at the surface's size.
  assert.deepEqual(m.apply({ type: 'FrameEnd', frame: 1 }), {
    frame: 1,
    whole: true,
    rect: [0, 0, 8, 6],
    size: [8, 6],
  });
  assert.deepEqual(at(m, 3, 5), [255, 0, 0, 255]);
  assert.deepEqual(at(m, 4, 0), [0, 0, 255, 255]);
  // The next frame presents the bounding box of its rects, once.
  m.apply({ type: 'FrameBegin', frame: 2 });
  m.apply(codec(1, 1, 2, 1, fill(2, 1, [1, 2, 3])));
  m.apply(codec(5, 3, 1, 2, fill(1, 2, [4, 5, 6])));
  assert.deepEqual(m.apply({ type: 'FrameEnd', frame: 2 }), {
    frame: 2,
    whole: false,
    rect: [1, 1, 5, 4],
    size: [8, 6],
  });
  assert.deepEqual(at(m, 2, 1), [1, 2, 3, 255]);
  assert.deepEqual(at(m, 5, 4), [4, 5, 6, 255]);
  assert.equal(rgbBytes(m.surface!).length, 8 * 6 * 3);
  assert.deepEqual([...rgbBytes(m.surface!).subarray(0, 3)], [255, 0, 0]);
  // The frame rules: no nesting, numbers that grow, and the open frame's FrameEnd.
  assert.equal(rule(() => m.apply({ type: 'FrameEnd', frame: 3 })), 4);
  m.apply({ type: 'FrameBegin', frame: 3 });
  assert.equal(rule(() => m.apply({ type: 'FrameBegin', frame: 4 })), 4);
  assert.equal(rule(() => m.apply({ type: 'FrameEnd', frame: 4 })), 4);
  assert.equal(rule(() => m.apply({ type: 'Epoch', epoch: 2, reason: 'resize' })), 3);
  m.apply({ type: 'FrameEnd', frame: 3 });
  assert.equal(rule(() => m.apply({ type: 'FrameBegin', frame: 3 })), 4);
  // Drawing outside a frame.
  assert.equal(rule(() => m.apply(codec(0, 0, 1, 1, fill(1, 1, [0, 0, 0])))), 3);
});

test('SurfaceToSurface copies overlapping rects as a copy would', () => {
  const m = new DisplayModel();
  for (const s of start) m.apply(s);
  // A row of distinct pixels across the top.
  m.apply({ type: 'FrameBegin', frame: 1 });
  const row = new Uint8Array(8 * 4);
  for (let x = 0; x < 8; x++) row.set([x * 10, 0, 0, 255], x * 4);
  m.apply(codec(0, 0, 8, 1, row));
  m.apply({ type: 'FrameEnd', frame: 1 });
  // Copy x 0–5 two to the right, onto itself: a naive left-to-right copy would smear x 0 and 1.
  m.apply({ type: 'FrameBegin', frame: 2 });
  m.apply({ type: 'SurfaceToSurface', source: 1, rect: [0, 0, 6, 1], destination: 1, points: [2, 0] });
  assert.deepEqual(m.apply({ type: 'FrameEnd', frame: 2 })?.rect, [2, 0, 6, 1]);
  const reds = Array.from({ length: 8 }, (_, x) => at(m, x, 0)[0]);
  assert.deepEqual(reds, [0, 10, 0, 10, 20, 30, 40, 50]);
  // Two destinations from one source, each placed from the source as it was.
  m.apply({ type: 'FrameBegin', frame: 3 });
  m.apply({ type: 'SurfaceToSurface', source: 1, rect: [2, 0, 2, 1], destination: 1, points: [0, 2, 3, 0] });
  m.apply({ type: 'FrameEnd', frame: 3 });
  assert.deepEqual([at(m, 0, 2)[0], at(m, 1, 2)[0], at(m, 3, 0)[0], at(m, 4, 0)[0]], [0, 10, 0, 10]);
});

test('a rect outside its surface is invalid', () => {
  const m = new DisplayModel();
  for (const s of start) m.apply(s);
  m.apply({ type: 'FrameBegin', frame: 1 });
  assert.equal(rule(() => m.apply(codec(6, 0, 3, 1, fill(3, 1, [9, 9, 9])))), 5);
  assert.equal(rule(() => m.apply(codec(0, 5, 1, 2, fill(1, 2, [9, 9, 9])))), 5);
  assert.equal(rule(() => m.apply({ ...codec(0, 0, 1, 1, fill(1, 1, [9, 9, 9])), surface: 2 } as DisplayMessage)), 5);
  assert.equal(
    rule(() => m.apply({ type: 'SurfaceToSurface', source: 1, rect: [7, 0, 2, 1], destination: 1, points: [0, 0] })),
    5,
  );
  assert.equal(
    rule(() => m.apply({ type: 'SurfaceToSurface', source: 1, rect: [0, 0, 2, 1], destination: 1, points: [0, 0, 7, 0] })),
    5,
  );
  // Nothing of a rejected message was drawn.
  assert.deepEqual(at(m, 7, 0), [0, 0, 0, 255]);
});

test("a payload that doesn't decompress to its rect is invalid", () => {
  const m = new DisplayModel();
  for (const s of start) m.apply(s);
  m.apply({ type: 'FrameBegin', frame: 1 });
  const red = fill(2, 2, [255, 0, 0]);
  // A frame of fewer bytes, of more, garbage, two frames, and no content size.
  const short = rawFrame(red.subarray(0, 12));
  const long = rawFrame(fill(3, 2, [255, 0, 0]));
  const twice = Uint8Array.from([...rawFrame(red), ...rawFrame(red)]);
  const noSize = rawFrame(red).slice();
  noSize[4] = 0x00; // no single segment, no content size: the window byte would follow
  for (const payload of [short, long, Uint8Array.of(1, 2, 3, 4, 5, 6, 7), twice, noSize]) {
    assert.equal(rule(() => m.apply({ type: 'Codec', surface: 1, codec: 1, x: 0, y: 0, width: 2, height: 2, payload })), 6);
  }
  // A frame whose header states the rect's size but whose blocks hold less.
  const lying = rawFrame(red.subarray(0, 12));
  lying.set([16, 0, 0, 0], 5);
  assert.equal(decompressExact(lying, 16), null);
  assert.equal(frameHeader(rawFrame(red))?.contentSize, 16);
  assert.deepEqual(decompressExact(rawFrame(red), 16), red);
  assert.deepEqual(at(m, 0, 0), [0, 0, 0, 255]);
});

test('an Epoch drops the surfaces and keeps the last frame shown', () => {
  const m = new DisplayModel();
  // A viewer's first message must be an Epoch.
  assert.equal(rule(() => m.apply(start[1]!)), 1);
  for (const s of start) m.apply(s);
  m.apply({ type: 'FrameBegin', frame: 1 });
  m.apply(codec(0, 0, 8, 6, fill(8, 6, [7, 7, 7])));
  assert.equal(m.apply({ type: 'FrameEnd', frame: 1 })?.whole, true);
  // A new epoch: no surface until CreateSurface, and nothing presented until its first FrameEnd,
  // which takes the new size and is drawn whole.
  assert.equal(m.apply({ type: 'Epoch', epoch: 2, reason: 'resize' }), null);
  assert.equal(m.surface, null);
  m.apply({ type: 'FrameBegin', frame: 2 });
  assert.equal(rule(() => m.apply(codec(0, 0, 1, 1, fill(1, 1, [0, 0, 0])))), 5);
  assert.equal(rule(() => m.apply({ type: 'FrameEnd', frame: 2 })), 5);
  const m2 = new DisplayModel();
  for (const s of start) m2.apply(s);
  m2.apply({ type: 'Epoch', epoch: 2, reason: 'resize' });
  m2.apply({ type: 'CreateSurface', surface: 1, width: 4, height: 3 });
  // A second surface in one epoch, and an Epoch that doesn't grow.
  assert.equal(rule(() => m2.apply({ type: 'CreateSurface', surface: 2, width: 4, height: 3 })), 2);
  assert.equal(rule(() => m2.apply({ type: 'Epoch', epoch: 2, reason: 'refresh' })), 1);
  // The layout messages are RDP's, which never reach the rects path: rule 2 there.
  assert.equal(rule(() => m2.apply({ type: 'Layout', width: 4, height: 3 })), 2);
  assert.equal(rule(() => m2.apply({ type: 'DeleteSurface', surface: 1 })), 2);
  assert.equal(rule(() => m2.apply({ type: 'MapSurfaceToOutput', surface: 1, x: 0, y: 0 })), 2);
  m2.apply({ type: 'FrameBegin', frame: 1 });
  m2.apply(codec(1, 1, 1, 1, fill(1, 1, [9, 9, 9])));
  assert.deepEqual(m2.apply({ type: 'FrameEnd', frame: 1 }), { frame: 1, whole: true, rect: [0, 0, 4, 3], size: [4, 3] });
  assert.deepEqual(at(m2, 0, 0), [0, 0, 0, 255]);
  // A new attachment starts again at an Epoch, whatever came before.
  m2.begin();
  assert.equal(m2.surface, null);
  assert.equal(rule(() => m2.apply({ type: 'FrameBegin', frame: 9 })), 1);
  m2.apply({ type: 'Epoch', epoch: 5, reason: 'refresh' });
});

test("Tight's JPEG comes decoded with its message, and draws its rect as any codec does", () => {
  const m = new DisplayModel();
  for (const msg of start) m.apply(msg);
  m.apply({ type: 'FrameBegin', frame: 1 });
  const jpeg: DisplayMessage = { type: 'Codec', surface: 1, codec: 13, x: 2, y: 1, width: 3, height: 2, payload: new Uint8Array([0xff, 0xd8]) };
  // The worker decodes it first: without its pixels, or with too few, nothing is drawn.
  assert.equal(rule(() => m.apply(jpeg)), 5);
  assert.equal(rule(() => m.apply(jpeg, new Uint8ClampedArray(3 * 2 * 4 - 4))), 6);
  assert.deepEqual(at(m, 2, 1), [0, 0, 0, 255]);
  m.apply(jpeg, new Uint8ClampedArray(fill(3, 2, [9, 8, 7])));
  assert.deepEqual(at(m, 2, 1), [9, 8, 7, 255]);
  assert.deepEqual(at(m, 4, 2), [9, 8, 7, 255]);
  assert.deepEqual(at(m, 5, 1), [0, 0, 0, 255]);
  assert.deepEqual(m.apply({ type: 'FrameEnd', frame: 1 }), { frame: 1, whole: true, rect: [0, 0, 8, 6], size: [8, 6] });
});
