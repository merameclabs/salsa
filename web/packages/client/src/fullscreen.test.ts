import assert from 'node:assert/strict';
import { afterEach, beforeEach, test } from 'node:test';

import { FullScreen, type FullScreenHooks } from './fullscreen.ts';

// A page with full screen and Chromium's keyboard lock, faked on the globals: the document fires
// `fullscreenchange` as a browser does, and the keyboard counts its lock and unlock calls.

class FakeDocument extends EventTarget {
  fullscreenElement: object | null = null;

  change(element: object | null): void {
    this.fullscreenElement = element;
    this.dispatchEvent(new Event('fullscreenchange'));
  }

  async exitFullscreen(): Promise<void> {
    this.change(null);
  }
}

class FakeKeyboard {
  locked = false;
  readonly calls: string[] = [];

  async lock(): Promise<void> {
    this.locked = true;
    this.calls.push('lock');
  }

  unlock(): void {
    this.locked = false;
    this.calls.push('unlock');
  }
}

let doc: FakeDocument;
let keyboard: FakeKeyboard;
const saved = {
  document: Object.getOwnPropertyDescriptor(globalThis, 'document'),
  navigator: Object.getOwnPropertyDescriptor(globalThis, 'navigator'),
};

beforeEach(() => {
  doc = new FakeDocument();
  keyboard = new FakeKeyboard();
  Object.defineProperty(globalThis, 'document', { value: doc, configurable: true, writable: true });
  Object.defineProperty(globalThis, 'navigator', { value: { keyboard }, configurable: true, writable: true });
});

afterEach(() => {
  for (const [name, descriptor] of Object.entries(saved)) {
    if (descriptor === undefined) delete (globalThis as Record<string, unknown>)[name];
    else Object.defineProperty(globalThis, name, descriptor);
  }
});

function panel(): Element {
  const element = {
    async requestFullscreen(): Promise<void> {
      doc.change(element);
    },
  };
  return element as unknown as Element;
}

function hooks(): FullScreenHooks & { entered: () => void; count: () => number } {
  let entered = 0;
  return { entered: () => void entered++, refused: () => {}, allowed: () => true, count: () => entered };
}

test('a full screen holds its keyboard lock after another one in the page has come and gone', async () => {
  const first = new FullScreen(panel(), null, hooks());
  const second = new FullScreen(panel(), null, hooks());

  await first.enter();
  assert.equal(first.lock, 'keyboard');
  await first.exit();
  assert.equal(keyboard.locked, false);

  // The second session's full screen: the first instance's listener sees the change, and must
  // leave the lock the second one took alone.
  await second.enter();
  assert.equal(second.active, true);
  assert.equal(second.lock, 'keyboard');
  assert.equal(keyboard.locked, true);
  assert.deepEqual(keyboard.calls, ['lock', 'unlock', 'lock']);

  // And the other way round, with the second instance's listener still there.
  await second.exit();
  await first.enter();
  assert.equal(first.lock, 'keyboard');
  assert.equal(keyboard.locked, true);
  assert.deepEqual(keyboard.calls, ['lock', 'unlock', 'lock', 'unlock', 'lock']);
});

test("the browser's own way out unlocks the keyboard of the full screen that ended, once", async () => {
  const first = new FullScreen(panel(), null, hooks());
  new FullScreen(panel(), null, hooks());
  await first.enter();
  doc.change(null);
  assert.equal(first.active, false);
  assert.equal(first.lock, null);
  assert.deepEqual(keyboard.calls, ['lock', 'unlock']);
});

test("an instance that never entered full screen doesn't unlock the keyboard when another's ends", async () => {
  const idle = new FullScreen(panel(), null, hooks());
  const other = new FullScreen(panel(), null, hooks());
  await other.enter();
  await other.exit();
  assert.deepEqual(keyboard.calls, ['lock', 'unlock']);
  assert.equal(idle.active, false);
});

test('dispose ends the full screen and removes the listener', async () => {
  const first = new FullScreen(panel(), null, hooks());
  await first.enter();
  first.dispose();
  await Promise.resolve();
  assert.equal(doc.fullscreenElement, null);
  assert.deepEqual(keyboard.calls, ['lock', 'unlock']);

  // A disposed instance doesn't enter again, and sees nothing of a later full screen.
  await first.enter();
  assert.equal(first.active, false);
  const second = new FullScreen(panel(), null, hooks());
  await second.enter();
  doc.change(null);
  assert.deepEqual(keyboard.calls, ['lock', 'unlock', 'lock', 'unlock']);
});

test('an instance disposed while its request was pending leaves full screen once the browser enters it', async () => {
  let enter: () => void = () => {};
  const element = {
    requestFullscreen: () =>
      new Promise<void>((resolve) => {
        enter = () => {
          doc.change(element);
          resolve();
        };
      }),
  };
  const h = hooks();
  const late = new FullScreen(element as unknown as Element, null, h);
  const entering = late.enter();
  late.dispose();
  enter();
  await entering;
  assert.equal(doc.fullscreenElement, null);
  assert.equal(keyboard.locked, false);
  assert.equal(h.count(), 0);
});
