// When a page that opened on a session prepares for its next one (first-picture.ts).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { PREPARE_AFTER_MS, SETTLE_MS, type PictureWatch, afterFirstPicture } from './first-picture.ts';

function watch() {
  let heard: (() => void) | null = null;
  let timer: { run: () => void; ms: number } | null = null;
  const w: PictureWatch = {
    listen: (h) => {
      heard = h;
      return () => void (heard = null);
    },
    setTimeout: (run, ms) => (timer = { run, ms }),
    clearTimeout: () => void (timer = null),
  };
  return { w, picture: () => heard?.(), listening: () => heard !== null, timer: () => timer };
}

test('the work waits for the first picture and a moment more, and runs once', () => {
  const { w, picture, listening, timer } = watch();
  let ran = 0;
  afterFirstPicture(() => void ran++, w);
  assert.equal(ran, 0, 'not while the session opens');
  assert.equal(timer()?.ms, PREPARE_AFTER_MS);
  picture();
  assert.equal(ran, 0, 'nor at the picture itself: the session is still drawing');
  assert.equal(listening(), false, 'no longer listening');
  assert.equal(timer()?.ms, SETTLE_MS);
  picture();
  timer()?.run();
  assert.equal(ran, 1);
  assert.equal(timer(), null, 'nor waiting');
});

test('with no picture it runs when the time is up; given up, never', () => {
  const late = watch();
  let ran = 0;
  afterFirstPicture(() => void ran++, late.w);
  late.timer()?.run();
  assert.equal(ran, 1);
  assert.equal(late.listening(), false);

  const gone = watch();
  const stop = afterFirstPicture(() => void ran++, gone.w);
  gone.picture();
  const pending = gone.timer();
  stop();
  pending?.run();
  assert.equal(ran, 1);
});
