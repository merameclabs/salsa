import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { DisplayMessage } from '../swp/display.ts';
import { LayoutModel, MAX_CACHE_BYTES, MAX_SURFACES, type Op } from './layout.ts';
import { DisplayError } from './model.ts';

const epoch = (n: number): DisplayMessage => ({ type: 'Epoch', epoch: n, reason: n === 1 ? 'start' : 'refresh' });
const layout = (width: number, height: number): DisplayMessage => ({ type: 'Layout', width, height });
const create = (surface: number, width: number, height: number): DisplayMessage => ({
  type: 'CreateSurface',
  surface,
  width,
  height,
});
const place = (surface: number, x: number, y: number): DisplayMessage => ({ type: 'MapSurfaceToOutput', surface, x, y });
const begin = (frame: number): DisplayMessage => ({ type: 'FrameBegin', frame });
const end = (frame: number): DisplayMessage => ({ type: 'FrameEnd', frame });
const fill = (surface: number, rects: number[]): DisplayMessage => ({
  type: 'SolidFill',
  surface,
  color: Uint8Array.of(1, 2, 3),
  rects,
});
const copy = (source: number, rect: [number, number, number, number], destination: number, points: number[]): DisplayMessage => ({
  type: 'SurfaceToSurface',
  source,
  rect,
  destination,
  points,
});
const store = (surface: number, slot: number, rect: [number, number, number, number]): DisplayMessage => ({
  type: 'SurfaceToCache',
  surface,
  slot,
  rect,
});
const paste = (slot: number, surface: number, points: number[]): DisplayMessage => ({
  type: 'CacheToSurface',
  slot,
  surface,
  points,
});
const evict = (slot: number): DisplayMessage => ({ type: 'EvictCache', slot });
const codec = (surface: number, c: number, rect: [number, number, number, number], payload: Uint8Array): DisplayMessage => ({
  type: 'Codec',
  surface,
  codec: c,
  x: rect[0],
  y: rect[1],
  width: rect[2],
  height: rect[3],
  payload,
});

/** A model past `messages`, which keep every rule; their operations. */
function started(messages: DisplayMessage[]): { model: LayoutModel; ops: Op[] } {
  const model = new LayoutModel();
  const ops = messages.flatMap((m) => model.apply(m));
  return { model, ops };
}

/** The rule `m` breaks, which leaves no operation and the model as it was. */
function breaks(model: LayoutModel, m: DisplayMessage): number {
  const before = JSON.stringify([model.output, model.placed(), model.cache]);
  let ops: Op[] | undefined;
  try {
    ops = model.apply(m);
  } catch (e) {
    if (!(e instanceof DisplayError)) throw e;
    assert.equal(JSON.stringify([model.output, model.placed(), model.cache]), before, `${m.type} changed the model`);
    return e.rule;
  }
  assert.fail(`${m.type} broke no rule, and gave ${JSON.stringify(ops)}`);
}

const opening = [epoch(1), layout(200, 100), create(1, 64, 48), create(2, 32, 32), place(1, 0, 0)];

test("a layout epoch's rules hold before anything is drawn", () => {
  // Rule 1: an Epoch first, and epochs that grow.
  assert.equal(breaks(new LayoutModel(), layout(10, 10)), 1);
  assert.equal(breaks(new LayoutModel(), begin(1)), 1);
  let { model } = started([epoch(2)]);
  assert.equal(breaks(model, epoch(2)), 1);
  assert.equal(breaks(model, epoch(1)), 1);
  // Rule 2: a layout epoch's commands before its Layout; a surface that exists; the budgets.
  ({ model } = started([epoch(1)]));
  for (const m of [create(1, 4, 4), place(1, 0, 0), { type: 'DeleteSurface', surface: 1 } as DisplayMessage, evict(1)]) {
    assert.equal(breaks(model, m), 2, m.type);
  }
  ({ model } = started(opening));
  assert.equal(breaks(model, create(1, 4, 4)), 2);
  ({ model } = started([epoch(1), layout(10, 10), create(1, 8192, 4096)]));
  assert.equal(breaks(model, create(2, 1, 1)), 2, 'the pixel budget');
  ({ model } = started([epoch(1), layout(10, 10), ...Array.from({ length: MAX_SURFACES }, (_, i) => create(i + 1, 1, 1))]));
  assert.equal(breaks(model, create(MAX_SURFACES + 1, 1, 1)), 2, 'the surface budget');
  // Rule 3: drawing outside a frame; an Epoch or a Layout inside one.
  ({ model } = started(opening));
  for (const m of [
    fill(1, [0, 0, 1, 1]),
    copy(1, [0, 0, 1, 1], 1, [2, 2]),
    codec(1, 2, [0, 0, 1, 1], new Uint8Array(4)),
  ]) {
    assert.equal(breaks(model, m), 3, m.type);
  }
  model.apply(store(1, 1, [0, 0, 2, 2]));
  assert.equal(breaks(model, paste(1, 1, [0, 0])), 3);
  model.apply(begin(1));
  assert.equal(breaks(model, epoch(2)), 3);
  assert.equal(breaks(model, layout(10, 10)), 3);
  // Rule 4: frames in order, ended by their own FrameEnd.
  assert.equal(breaks(model, begin(2)), 4);
  assert.equal(breaks(model, end(2)), 4);
  model.apply(end(1));
  assert.equal(breaks(model, begin(1)), 4);
  assert.equal(breaks(model, end(1)), 4);
  // Rule 5: surfaces and rects that exist and fit; slots that hold a bitmap.
  model.apply(begin(2));
  for (const m of [
    fill(9, [0, 0, 1, 1]),
    fill(1, [60, 0, 5, 1]),
    fill(1, [0, 0, 1, 1, 0, 40, 1, 9]),
    codec(9, 2, [0, 0, 1, 1], new Uint8Array(4)),
    codec(1, 2, [63, 0, 2, 1], new Uint8Array(8)),
    copy(9, [0, 0, 1, 1], 1, [0, 0]),
    copy(1, [0, 0, 1, 1], 9, [0, 0]),
    copy(1, [60, 40, 8, 8], 1, [0, 0]),
    copy(1, [0, 0, 8, 8], 2, [30, 0]),
    store(9, 2, [0, 0, 1, 1]),
    store(1, 2, [0, 40, 1, 9]),
    paste(2, 1, [0, 0]),
    paste(1, 2, [31, 0]),
    paste(1, 9, [0, 0]),
    evict(2),
    place(9, 0, 0),
    { type: 'DeleteSurface', surface: 9 } as DisplayMessage,
  ]) {
    assert.equal(breaks(model, m), 5, JSON.stringify(m));
  }
  // Rule 6: what a payload's size alone tells: an uncompressed payload of the wrong length, and a
  // Progressive rect that isn't its whole surface.
  assert.equal(breaks(model, codec(1, 2, [0, 0, 2, 2], new Uint8Array(15))), 6);
  assert.equal(breaks(model, codec(1, 5, [0, 0, 64, 47], new Uint8Array(4))), 6);
  assert.equal(breaks(model, codec(1, 5, [1, 0, 63, 48], new Uint8Array(4))), 6);
  // Rule 7: the cache's budget, counted after a slot's old bitmap goes.
  ({ model } = started([epoch(1), layout(10, 10), create(1, 8192, 4096)]));
  const big: [number, number, number, number] = [0, 0, 8192, 3200];
  model.apply(store(1, 1, big));
  model.apply(store(1, 1, big));
  assert.equal(breaks(model, store(1, 2, [0, 0, 8192, 1])), 7);
  assert.equal(model.cache[1], 8192 * 3200 * 4);
  assert.ok(model.cache[1] + 8192 * 4 > MAX_CACHE_BYTES);
  // And a frame needs its output.
  ({ model } = started([epoch(1), begin(1)]));
  assert.equal(breaks(model, end(1)), 5);
});

test('fills, copies and the cache become compositor operations in order', () => {
  const { model } = started(opening);
  const ops = [
    begin(3),
    fill(1, [0, 0, 4, 4, 8, 8, 2, 2]),
    copy(1, [0, 0, 4, 4], 2, [1, 1, 10, 10]),
    copy(1, [0, 0, 8, 8], 1, [2, 2]),
    store(1, 5, [0, 0, 4, 4]),
    paste(5, 2, [0, 0, 20, 20]),
    codec(2, 2, [0, 0, 1, 1], Uint8Array.of(1, 2, 3, 4)),
    codec(1, 5, [0, 0, 64, 48], Uint8Array.of(9)),
    evict(5),
    end(3),
  ].flatMap((m) => model.apply(m));
  assert.deepEqual(
    ops.map((o) => o.type),
    ['frameBegin', 'fill', 'copy', 'copy', 'store', 'paste', 'codec', 'codec', 'evict', 'frameEnd'],
  );
  assert.deepEqual(ops[1], {
    type: 'fill',
    surface: 1,
    color: [1, 2, 3],
    rects: [
      [0, 0, 4, 4],
      [8, 8, 2, 2],
    ],
  });
  assert.deepEqual(ops[2], { type: 'copy', source: 1, rect: [0, 0, 4, 4], destination: 2, points: [[1, 1], [10, 10]] });
  assert.deepEqual(ops[5], { type: 'paste', slot: 5, surface: 2, points: [[0, 0], [20, 20]] });
  // A codec operation carries its surface's size, which the Progressive decoder needs.
  assert.deepEqual(ops[7], { type: 'codec', surface: 1, codec: 5, rect: [0, 0, 64, 48], size: [64, 48], payload: Uint8Array.of(9) });
  assert.deepEqual(ops[9], { type: 'frameEnd', frame: 3 });
  assert.deepEqual(model.cache, [0, 0]);
  // The cache needs no frame to store or evict, as salsa frame's.
  assert.deepEqual(model.apply(store(2, 1, [0, 0, 2, 2])), [{ type: 'store', surface: 2, slot: 1, rect: [0, 0, 2, 2] }]);
  assert.deepEqual(model.apply(evict(1)), [{ type: 'evict', slot: 1 }]);
});

test('a Layout resizes the output and keeps the surfaces, the cache and their places', () => {
  const { model } = started([...opening, place(2, 10, 10), place(1, 5, 5), store(1, 3, [0, 0, 8, 8])]);
  assert.deepEqual(model.placed(), [
    [2, 10, 10],
    [1, 5, 5],
  ]);
  assert.deepEqual(model.apply(layout(300, 150)), [{ type: 'output', width: 300, height: 150 }]);
  assert.deepEqual(model.output, [300, 150]);
  assert.deepEqual(model.placed(), [
    [2, 10, 10],
    [1, 5, 5],
  ]);
  assert.deepEqual(model.cache, [1, 8 * 8 * 4]);
  assert.deepEqual(model.surfaceSize(1), [64, 48]);
  // A paste from the kept slot draws.
  model.apply(begin(1));
  assert.deepEqual(model.apply(paste(3, 2, [0, 0])), [{ type: 'paste', slot: 3, surface: 2, points: [[0, 0]] }]);
  model.apply(end(1));
  // A surface deleted keeps the cache, and goes from the placements.
  assert.deepEqual(model.apply({ type: 'DeleteSurface', surface: 2 }), [{ type: 'delete', surface: 2 }]);
  assert.deepEqual(model.placed(), [[1, 5, 5]]);
  assert.deepEqual(model.cache, [1, 256]);
  // Made again, it is a new surface, unplaced.
  assert.deepEqual(model.apply(create(2, 16, 16)), [{ type: 'create', surface: 2, width: 16, height: 16 }]);
  assert.deepEqual(model.surfaceSize(2), [16, 16]);
  assert.deepEqual(model.placed(), [[1, 5, 5]]);
});

test('an Epoch resets everything', () => {
  const { model } = started([...opening, store(1, 3, [0, 0, 8, 8]), begin(4), end(4)]);
  assert.deepEqual(model.apply(epoch(2)), [{ type: 'epoch' }]);
  assert.equal(model.output, null);
  assert.deepEqual(model.placed(), []);
  assert.deepEqual(model.cache, [0, 0]);
  assert.equal(model.surfaceSize(1), null);
  // Its Layout comes first again, and frames keep counting up across epochs.
  assert.equal(breaks(model, create(1, 4, 4)), 2);
  model.apply(layout(10, 10));
  model.apply(create(1, 4, 4));
  assert.equal(breaks(model, begin(4)), 4);
  model.apply(begin(5));
  assert.equal(breaks(model, paste(3, 1, [0, 0])), 5, 'the cache went with the epoch');
  // A new attachment starts from no epoch.
  model.begin();
  assert.equal(breaks(model, layout(10, 10)), 1);
  assert.deepEqual(model.apply(epoch(1)), [{ type: 'epoch' }]);
});
