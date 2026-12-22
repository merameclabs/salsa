import assert from 'node:assert/strict';
import { test } from 'node:test';

import { FastForward } from './fast-forward.ts';

test("a FrameEnd with a later FrameEnd waiting behind it isn't presented", () => {
  const ff = new FastForward();
  // One at a time: each is presented.
  ff.arrived();
  assert.equal(ff.turn(), true);
  ff.arrived();
  assert.equal(ff.turn(), true);
  assert.equal(ff.skipped, 0);
  // A burst of three before the first's turn: only the last is presented.
  ff.arrived();
  ff.arrived();
  ff.arrived();
  assert.equal(ff.turn(), false);
  assert.equal(ff.turn(), false);
  assert.equal(ff.turn(), true);
  assert.equal(ff.skipped, 2);
  // One arriving while the other's turn is under way still counts as waiting.
  ff.arrived();
  ff.arrived();
  assert.equal(ff.turn(), false);
  ff.arrived();
  assert.equal(ff.turn(), false);
  assert.equal(ff.turn(), true);
  assert.equal(ff.skipped, 4);
  // A new attachment forgets what waited.
  ff.arrived();
  ff.arrived();
  ff.reset();
  ff.arrived();
  assert.equal(ff.turn(), true);
});
