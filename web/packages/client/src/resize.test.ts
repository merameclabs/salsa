import assert from 'node:assert/strict';
import { test } from 'node:test';

import { desktopRequest } from './desktop-size.ts';
import type { Timers } from './pointer.ts';
import { type Asked, RESIZE_SETTLE_MS, ResizeRequester } from './resize.ts';

/** A timer driven by hand: `advance(ms)` runs what falls due. */
class FakeTimer implements Timers {
  now = 0;
  #next = 1;
  readonly #due = new Map<number, { at: number; fn: () => void }>();
  setTimeout(fn: () => void, ms: number): unknown {
    const id = this.#next++;
    this.#due.set(id, { at: this.now + ms, fn });
    return id;
  }
  clearTimeout(handle: unknown): void {
    this.#due.delete(handle as number);
  }
  advance(ms: number): void {
    const end = this.now + ms;
    for (;;) {
      const next = [...this.#due.entries()].filter(([, d]) => d.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (next === undefined) break;
      this.#due.delete(next[0]);
      this.now = next[1].at;
      next[1].fn();
    }
    this.now = end;
  }
}

function requester(): { r: ResizeRequester; sent: (Asked & { at: number })[]; timer: FakeTimer } {
  const timer = new FakeTimer();
  const sent: (Asked & { at: number })[] = [];
  const r = new ResizeRequester((a) => sent.push({ ...a, at: timer.now }), timer);
  return { r, sent, timer };
}

test('a request goes once the box has held its size for 250 ms', () => {
  const { r, sent, timer } = requester();
  r.opened(desktopRequest(1280, 800, 1));
  r.owner(true);
  // A drag: six sizes 40 ms apart. Nothing goes while it moves.
  for (const w of [1250, 1220, 1190, 1160, 1130, 1100]) {
    r.measured(desktopRequest(w, 750, 1));
    timer.advance(40);
  }
  assert.equal(sent.length, 0);
  timer.advance(RESIZE_SETTLE_MS - 40 - 1);
  assert.equal(sent.length, 0, 'not before 250 ms');
  timer.advance(1);
  assert.deepEqual(sent, [{ width: 1100, height: 750, scale: 100, at: 200 + RESIZE_SETTLE_MS }]);
  assert.deepEqual(r.last, { width: 1100, height: 750, scale: 100 });
  // A measurement equal to the one waiting doesn't start the wait again.
  r.measured(desktopRequest(1000, 700, 1));
  timer.advance(200);
  r.measured(desktopRequest(1000, 700, 1));
  timer.advance(50);
  assert.equal(sent.length, 2);
  assert.equal(sent.at(1)?.width, 1000);
});

test('a change of device pixel ratio asks again', () => {
  const { r, sent, timer } = requester();
  r.opened(desktopRequest(1280, 800, 1));
  r.owner(true);
  // The window moves to a screen at 2: the same box, twice the pixels, at scale 200.
  r.measured(desktopRequest(1280, 800, 2));
  timer.advance(RESIZE_SETTLE_MS);
  assert.deepEqual(sent, [{ width: 2560, height: 1600, scale: 200, at: RESIZE_SETTLE_MS }]);
  // And back.
  r.measured(desktopRequest(1280, 800, 1));
  timer.advance(RESIZE_SETTLE_MS);
  assert.deepEqual(sent.at(-1), { width: 1280, height: 800, scale: 100, at: 2 * RESIZE_SETTLE_MS });
  // The scale alone changing is a new request: a box that hits the cap at another ratio.
  r.opened({ width: 3840, height: 2160, scale: 150 });
  r.measured({ width: 3840, height: 2160, scale: 125 });
  timer.advance(RESIZE_SETTLE_MS);
  assert.deepEqual(sent.at(-1), { width: 3840, height: 2160, scale: 125, at: 3 * RESIZE_SETTLE_MS });
});

test("nothing goes for the size last asked for, or while the page doesn't own the desktop's size", () => {
  const { r, sent, timer } = requester();
  // Before Opened (and for a vnc or joined session): not the owner.
  r.opened(desktopRequest(1280, 800, 1));
  r.measured(desktopRequest(1100, 750, 1));
  timer.advance(1000);
  assert.equal(sent.length, 0);
  r.owner(true);
  // The Open's own size: nothing to ask.
  r.measured(desktopRequest(1280, 800, 1));
  timer.advance(1000);
  assert.equal(sent.length, 0);
  // A size that comes back to the last asked before the wait ends: nothing.
  r.measured(desktopRequest(1100, 750, 1));
  timer.advance(100);
  r.measured(desktopRequest(1280, 800, 1));
  timer.advance(1000);
  assert.equal(sent.length, 0);
  // Ownership lost while one waits: it never goes.
  r.measured(desktopRequest(1100, 750, 1));
  timer.advance(100);
  r.owner(false);
  timer.advance(1000);
  assert.equal(sent.length, 0);
  assert.equal(r.owns, false);
  // A joined page's measurements are dropped, and owning again later sends nothing by itself.
  r.measured(desktopRequest(900, 600, 1));
  r.owner(true);
  timer.advance(1000);
  assert.equal(sent.length, 0);
  // After a Resize, that size is the last asked.
  r.measured(desktopRequest(900, 600, 1));
  timer.advance(RESIZE_SETTLE_MS);
  assert.equal(sent.length, 1);
  r.measured(desktopRequest(900, 600, 1));
  timer.advance(1000);
  assert.equal(sent.length, 1);
});
