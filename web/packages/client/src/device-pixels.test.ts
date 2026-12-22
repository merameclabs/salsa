import assert from 'node:assert/strict';
import { test } from 'node:test';

import { devicePixelSize, observeDevicePixels } from './desktop.ts';

// Safari has no `device-pixel-content-box`, and its
// `ResizeObserver.observe` throws a TypeError at the option, which killed every desktop in its
// constructor. The view observes the content box there and takes the size at the screen's ratio.

class FakeObserver {
  readonly observed: [string, string | undefined][] = [];
  readonly boxes: readonly string[];
  constructor(boxes: readonly string[]) {
    this.boxes = boxes;
  }
  observe(target: Element, options?: ResizeObserverOptions): void {
    if (options?.box !== undefined && !this.boxes.includes(options.box)) {
      throw new TypeError('Type error');
    }
    this.observed.push([(target as unknown as { id: string }).id, options?.box]);
  }
}

const elements = [{ id: 'canvas' }, { id: 'gl' }] as unknown as Element[];

test('a browser with the device-pixel box has every element observed with it', () => {
  const o = new FakeObserver(['content-box', 'device-pixel-content-box']);
  assert.equal(observeDevicePixels(o, elements), 'device-pixel-content-box');
  assert.deepEqual(o.observed, [
    ['canvas', 'device-pixel-content-box'],
    ['gl', 'device-pixel-content-box'],
  ]);
});

test('a browser that throws at the device-pixel box (Safari) has every element observed by its content box', () => {
  const o = new FakeObserver(['content-box']);
  assert.equal(observeDevicePixels(o, elements), 'content-box');
  assert.deepEqual(o.observed, [
    ['canvas', 'content-box'],
    ['gl', 'content-box'],
  ]);
});

const box = (inlineSize: number, blockSize: number) => [{ inlineSize, blockSize }] as unknown as ResizeObserverSize[];

test('the size is the device-pixel box where there is one', () => {
  assert.deepEqual(
    devicePixelSize({ devicePixelContentBoxSize: box(1601, 999), contentBoxSize: box(800, 500) }, 2),
    [1601, 999],
  );
});

test('without a device-pixel box the size is the CSS size at the ratio, rounded', () => {
  const entry = { contentBoxSize: box(800.4, 500) } as unknown as ResizeObserverEntry;
  assert.deepEqual(devicePixelSize(entry, 1.5), [1201, 750]);
  assert.deepEqual(devicePixelSize({} as unknown as ResizeObserverEntry, 2), null);
});
