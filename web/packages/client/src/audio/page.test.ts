import assert from 'node:assert/strict';
import { afterEach, beforeEach, test } from 'node:test';

import { PageAudio } from './page.ts';

/** The contexts made, each with what the page's audio does to a new one. */
let made = 0;
let closed = 0;
/** The worklet module's load: never, unless a test settles it. */
let loaded: Promise<void> = new Promise(() => {});
class FakeContext {
  state = 'running';
  destination = {};
  onstatechange: (() => void) | null = null;
  audioWorklet = { addModule: (): Promise<void> => loaded };
  constructor() {
    made += 1;
  }
  close(): Promise<void> {
    closed += 1;
    this.state = 'closed';
    return Promise.resolve();
  }
  createGain(): { gain: { value: number }; connect(): void } {
    return { gain: { value: 1 }, connect: () => {} };
  }
  resume(): Promise<void> {
    return Promise.resolve();
  }
}

const saved = globalThis.AudioContext;
beforeEach(() => {
  made = 0;
  closed = 0;
  loaded = new Promise(() => {});
  Object.assign(globalThis, { AudioContext: FakeContext });
});
afterEach(() => {
  Object.assign(globalThis, { AudioContext: saved });
});


test('a context is made at a click only for a page that asks for sound, and for a desktop that has some', () => {
  const audio = new PageAudio(() => {}, 'audio-worklet.js');
  // The page can't play, or doesn't know yet: nothing is made.
  audio.ensure();
  assert.equal(made, 0);
  audio.asked = true;
  // A vnc desktop has no sound: its open's click makes none, and neither does a click into it.
  audio.soundless = true;
  audio.ensure();
  audio.ensure();
  assert.equal(made, 0);
  // A desktop that may have sound (an rdp open, a join): one context, once.
  audio.soundless = false;
  audio.ensure();
  audio.ensure();
  assert.equal(made, 1);
});

test("dispose closes the context, and a worklet that loads after makes no node and posts nothing", async () => {
  let load = (): void => {};
  loaded = new Promise((resolve) => (load = resolve));
  const posts: string[] = [];
  const audio = new PageAudio((m) => posts.push(m.type), 'audio-worklet.js');
  audio.asked = true;
  audio.ensure();
  assert.equal(made, 1);
  audio.dispose();
  assert.equal(closed, 1);
  // The module loads now: with no check this made an AudioWorkletNode (none exists here, so it
  // threw into the catch) on a closed context, and in a browser a timer nothing cleared.
  let nodes = 0;
  Object.assign(globalThis, { AudioWorkletNode: class { constructor() { nodes += 1; throw new Error('no node after dispose'); } } });
  try {
    load();
    for (let i = 0; i < 5; i++) await Promise.resolve();
  } finally {
    Reflect.deleteProperty(globalThis, 'AudioWorkletNode');
  }
  assert.equal(nodes, 0);
  assert.deepEqual(posts, []);
  // Nothing is made after: a late click's ensure() and a second dispose do nothing.
  audio.ensure();
  audio.dispose();
  assert.equal(made, 1);
  assert.equal(closed, 1);
});
