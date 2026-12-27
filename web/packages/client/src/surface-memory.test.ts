// The size each target's desktop last had (surface-memory.ts): read back as it was written,
// the newest of a bounded few, and nothing from storage that isn't its own.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { SURFACES_KEPT, SURFACES_KEY, lastSurface, rememberSurface } from './surface-memory.ts';

function storage(): { getItem(key: string): string | null; setItem(key: string, value: string): void; writes: number; items: Map<string, string> } {
  const items = new Map<string, string>();
  return {
    items,
    writes: 0,
    getItem: (key) => items.get(key) ?? null,
    setItem(key, value) {
      this.writes += 1;
      items.set(key, value);
    },
  };
}

test('a desktop\'s size is remembered by its target, and its newest size replaces the last', () => {
  const s = storage();
  assert.equal(lastSurface('desk', s), null);
  rememberSurface('desk', 1280, 800, s);
  rememberSurface('other', 1920, 1080, s);
  assert.deepEqual(lastSurface('desk', s), [1280, 800]);
  assert.deepEqual(lastSurface('other', s), [1920, 1080]);
  rememberSurface('desk', 1024, 768, s);
  assert.deepEqual(lastSurface('desk', s), [1024, 768]);
  // The same size of the target opened last writes nothing.
  const writes = s.writes;
  rememberSurface('desk', 1024, 768, s);
  assert.equal(s.writes, writes);
});

test('only the targets opened last are kept', () => {
  const s = storage();
  for (let i = 0; i < SURFACES_KEPT + 3; i++) rememberSurface(`t${i}`, 800 + i, 600, s);
  assert.equal(lastSurface('t0', s), null);
  assert.equal(lastSurface('t2', s), null);
  assert.deepEqual(lastSurface('t3', s), [803, 600]);
  // One opened again is the newest: it outlasts those opened since its first time.
  rememberSurface('t3', 803, 600, s);
  rememberSurface('new', 640, 480, s);
  assert.deepEqual(lastSurface('t3', s), [803, 600]);
  assert.equal(lastSurface('t4', s), null);
  assert.equal(Object.keys(JSON.parse(s.items.get(SURFACES_KEY)!) as object).length, SURFACES_KEPT);
});

test('a size that is none, storage that holds something else, and no storage give nothing', () => {
  const s = storage();
  for (const [w, h] of [[0, 600], [800, 0], [8193, 600], [800.5, 600], [Number.NaN, 600]] as const) rememberSurface('desk', w, h, s);
  assert.equal(s.writes, 0);
  for (const stored of ['not json', '[]', 'null', '{"desk":[0,600]}', '{"desk":[800]}', '{"desk":"800x600"}', '{"desk":[800,600,1]}']) {
    s.items.set(SURFACES_KEY, stored);
    assert.equal(lastSurface('desk', s), null, stored);
  }
  // What isn't a size goes when the next one is written.
  s.items.set(SURFACES_KEY, '{"bad":[0,0],"good":[800,600]}');
  rememberSurface('desk', 1280, 800, s);
  assert.deepEqual(JSON.parse(s.items.get(SURFACES_KEY)!), { good: [800, 600], desk: [1280, 800] });
  assert.equal(lastSurface('desk', null), null);
  rememberSurface('desk', 1280, 800, null);
  // Storage that refuses the write changes nothing, and throws nothing.
  const full = { getItem: () => null, setItem: () => { throw new Error('full'); } };
  rememberSurface('desk', 1280, 800, full);
});
