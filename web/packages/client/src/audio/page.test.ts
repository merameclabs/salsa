import assert from 'node:assert/strict';
import { afterEach, beforeEach, test } from 'node:test';

import { PageAudio } from './page.ts';

/** The contexts made, each with what the page's audio does to a new one. */
let made = 0;
class FakeContext {
  state = 'running';
  destination = {};
  onstatechange: (() => void) | null = null;
  audioWorklet = { addModule: (): Promise<void> => new Promise(() => {}) };
  constructor() {
    made += 1;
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
  Object.assign(globalThis, { AudioContext: FakeContext });
});
afterEach(() => {
  Object.assign(globalThis, { AudioContext: saved });
});

const storage = { getItem: () => null, setItem: () => {} };

test('a context is made at a click only for a page that asks for sound, and for a desktop that has some', () => {
  const audio = new PageAudio(() => {}, 'audio-worklet.js', storage);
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
