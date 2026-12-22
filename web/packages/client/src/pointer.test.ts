import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { PointerInput } from './net/protocol.ts';
import { type Clock, PointerSender, invertLayer, remotePointerBox, surfacePoint, swpButtons, wheelPixels } from './pointer.ts';

/** A clock whose time and timers the test moves. */
class FakeClock implements Clock {
  t = 0;
  #timers: { at: number; fn: () => void; id: number }[] = [];
  #next = 0;

  now(): number {
    return this.t;
  }

  setTimeout(fn: () => void, ms: number): unknown {
    const id = ++this.#next;
    this.#timers.push({ at: this.t + ms, fn, id });
    return id;
  }

  clearTimeout(handle: unknown): void {
    this.#timers = this.#timers.filter((t) => t.id !== handle);
  }

  /** Moves time to `t`, running the timers due. */
  advance(t: number): void {
    for (;;) {
      this.#timers.sort((a, b) => a.at - b.at);
      const due = this.#timers[0];
      if (due === undefined || due.at > t) break;
      this.#timers.shift();
      this.t = due.at;
      due.fn();
    }
    this.t = t;
  }
}

function sender(): { s: PointerSender; sent: (PointerInput & { t: number })[]; clock: FakeClock } {
  const clock = new FakeClock();
  const sent: (PointerInput & { t: number })[] = [];
  const s = new PointerSender((p) => sent.push({ ...p, t: clock.now() }), clock);
  return { s, sent, clock };
}

test('motion is coalesced to one Pointer per 4 ms', () => {
  const { s, sent, clock } = sender();
  // The first motion goes at once; the next ones within 4 ms wait, and the latest goes at 4 ms.
  s.move(1, 1);
  clock.advance(1);
  s.move(2, 2);
  clock.advance(2);
  s.move(3, 3);
  clock.advance(3);
  s.move(4, 4);
  assert.deepEqual(sent, [{ x: 1, y: 1, buttons: 0, t: 0 }]);
  clock.advance(4);
  assert.deepEqual(sent.at(-1), { x: 4, y: 4, buttons: 0, t: 4 });
  // A steady stream of 1 ms motion: never more than one Pointer per 4 ms, the last one sent.
  for (let t = 5; t <= 40; t++) {
    clock.advance(t);
    s.move(t, t);
  }
  clock.advance(60);
  for (let i = 1; i < sent.length; i++) {
    assert.ok(sent[i]!.t - sent[i - 1]!.t >= 4, `two Pointers ${sent[i]!.t - sent[i - 1]!.t} ms apart`);
  }
  assert.deepEqual(sent.at(-1), { x: 40, y: 40, buttons: 0, t: 44 });
  assert.ok(sent.length <= 2 + Math.ceil(40 / 4));
  // After a pause, motion goes at once again.
  const before = sent.length;
  s.move(7, 8);
  assert.equal(sent.length, before + 1);
  assert.deepEqual(swpButtons(1), 1);
  assert.deepEqual(swpButtons(4), 2);
  assert.deepEqual(swpButtons(2), 4);
  assert.deepEqual(swpButtons(7), 7);
});

test("a locked pointer's motion sums while it is coalesced, and every Pointer carries what wasn't sent", () => {
  const { s, sent, clock } = sender();
  s.lock(true);
  s.move(10, 10, 2, -1);
  clock.advance(1);
  s.move(13, 10, 3, 1);
  clock.advance(2);
  s.move(14, 11, 1, 1);
  assert.deepEqual(sent, [{ x: 10, y: 10, buttons: 0, dx: 2, dy: -1, t: 0 }]);
  clock.advance(4);
  assert.deepEqual(sent.at(-1), { x: 14, y: 11, buttons: 0, dx: 4, dy: 2, t: 4 });
  // A press overtakes motion waiting, and carries it; a release with none carries (0, 0).
  clock.advance(10);
  s.move(15, 11, 1, 0);
  s.move(16, 11, 1, 0);
  s.buttonsAt(16, 11, 1);
  s.buttonsAt(16, 11, 0);
  clock.advance(20);
  assert.deepEqual(
    sent.slice(-3).map(({ x, buttons, dx, dy }) => [x, buttons, dx, dy]),
    [
      [15, 0, 1, 0],
      [16, 1, 1, 0],
      [16, 0, 0, 0],
    ],
  );
  // More motion than one Pointer carries goes over the next ones.
  s.move(100, 11, 9000, 0);
  clock.advance(30);
  s.move(100, 11, 0, 0);
  assert.deepEqual(
    sent.slice(-2).map(({ dx }) => dx),
    [8191, 809],
  );
  // Unlocked, a Pointer carries none.
  s.lock(false);
  clock.advance(40);
  s.move(5, 5, 3, 3);
  assert.deepEqual(sent.at(-1), { x: 5, y: 5, buttons: 0, t: 40 });
});

test('buttons and wheel notches are sent at once, with their position', () => {
  const { s, sent, clock } = sender();
  s.move(10, 10);
  clock.advance(1);
  s.move(11, 11);
  // A press replaces the motion waiting, and goes now with its position.
  s.buttonsAt(12, 13, 1);
  assert.deepEqual(sent, [
    { x: 10, y: 10, buttons: 0, t: 0 },
    { x: 12, y: 13, buttons: 1, t: 1 },
  ]);
  clock.advance(10);
  assert.equal(sent.length, 2, "the replaced motion doesn't follow");
  // Motion while held carries the buttons.
  s.move(20, 21);
  assert.deepEqual(sent.at(-1), { x: 20, y: 21, buttons: 1, t: 10 });
  // A wheel notch, at once, at its position, with the buttons held.
  s.wheel(30, 31, 0, 50);
  assert.deepEqual(sent.at(-1), { x: 30, y: 31, buttons: 1, wheel: 2, t: 10 });
  s.buttonsAt(30, 31, 0);
  assert.deepEqual(sent.at(-1), { x: 30, y: 31, buttons: 0, t: 10 });
  // Released on blur only when a button is held.
  const n = sent.length;
  s.releaseButtons();
  assert.equal(sent.length, n);
  s.buttonsAt(5, 6, 4);
  s.releaseButtons();
  assert.deepEqual(sent.at(-1), { x: 5, y: 6, buttons: 0, t: 10 });
  // The canvas's position maps to surface pixels, clamped.
  const rect = { left: 100, top: 50, width: 512, height: 384 };
  assert.deepEqual(surfacePoint(100, 50, rect, 1024, 768), { x: 0, y: 0 });
  assert.deepEqual(surfacePoint(355.9, 242, rect, 1024, 768), { x: 511, y: 384 });
  assert.deepEqual(surfacePoint(10_000, -5, rect, 1024, 768), { x: 1023, y: 0 });
});

test('wheel deltas accumulate, 50 px a notch', () => {
  const { s, sent } = sender();
  // 20 + 20 is no notch yet; 20 more makes one, with 10 px left over.
  s.wheel(1, 1, 0, 20);
  s.wheel(1, 1, 0, 20);
  assert.equal(sent.length, 0);
  s.wheel(1, 1, 0, 20);
  assert.deepEqual(sent, [{ x: 1, y: 1, buttons: 0, wheel: 2, t: 0 }]);
  // Up: −110 more is −100 net of the 10 left: two notches up.
  s.wheel(1, 1, 0, -110);
  assert.deepEqual(
    sent.slice(1).map((p) => p.wheel),
    [1, 1],
  );
  // The horizontal axis accumulates on its own.
  s.wheel(1, 1, 49, 0);
  assert.equal(sent.length, 3);
  s.wheel(1, 1, 1, 0);
  s.wheel(1, 1, -100, 0);
  assert.deepEqual(
    sent.slice(3).map((p) => p.wheel),
    [4, 3, 3],
  );
  // Lines are 19 px, pages the canvas's size.
  assert.deepEqual(wheelPixels(0, 3, 1, { width: 800, height: 600 }), { dx: 0, dy: 57 });
  assert.deepEqual(wheelPixels(1, -1, 2, { width: 800, height: 600 }), { dx: 800, dy: -600 });
  assert.deepEqual(wheelPixels(2, 5, 0, { width: 800, height: 600 }), { dx: 2, dy: 5 });
});

test("a remote pointer puts its hotspot at the position, or an arrow's tip", () => {
  // A shape: its hotspot on the position, at its size (1 CSS px a desktop pixel).
  assert.deepEqual(remotePointerBox({ width: 16, height: 24, hot_x: 3, hot_y: 5 }, 400, 300), {
    left: 397,
    top: 295,
    width: 16,
    height: 24,
    arrow: false,
  });
  // A hotspot at the shape's corner, at the screen's edge.
  assert.deepEqual(remotePointerBox({ width: 2, height: 2, hot_x: 0, hot_y: 0 }, 0, 0), {
    left: 0,
    top: 0,
    width: 2,
    height: 2,
    arrow: false,
  });
  // No shape, or a 0 × 0 one: a 12 × 19 arrow, its tip at the position.
  for (const shape of [null, { width: 0, height: 0, hot_x: 0, hot_y: 0 }]) {
    assert.deepEqual(remotePointerBox(shape, 400, 300), { left: 400, top: 300, width: 12, height: 19, arrow: true });
  }
});

test("an XOR cursor's invert layer is white where it inverts and clear elsewhere", () => {
  const pixels = Uint8Array.from([255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 255, 0, 255, 255, 255, 255]);
  assert.deepEqual([...invertLayer(pixels)!], [255, 255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0]);
  assert.equal(invertLayer(Uint8Array.from([0, 0, 0, 0, 255, 255, 255, 255])), null);
});
