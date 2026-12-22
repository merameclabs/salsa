// Talk's shared state: what said alone pauses, and one panel listening at
// a time.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { listening, onListening, pauses, startTalk } from './talking.ts';

test('"stop" or "pause" said alone pauses; anything else said is words for the agent', () => {
  for (const said of ['Stop', 'stop.', ' Pause! ', 'STOP?']) assert.equal(pauses(said), true, said);
  for (const said of ['Stop the import when it’s done.', 'Don’t stop', 'pause it', 'Stop. Stop.', '']) assert.equal(pauses(said), false, said);
});

test('one panel listens at a time: another that turns Talk on ends the first', () => {
  const said: boolean[] = [];
  const off = onListening((on) => said.push(on));
  let firstStopped = 0;
  let endFirst: () => void = () => {};
  endFirst = startTalk(() => {
    firstStopped += 1;
    endFirst();
  });
  assert.equal(listening(), true);
  const endSecond = startTalk(() => assert.fail('the second is ended by its own panel'));
  assert.equal(firstStopped, 1);
  assert.equal(listening(), true);
  // The first's end, again, changes nothing of the second's.
  endFirst();
  assert.equal(listening(), true);
  endSecond();
  assert.equal(listening(), false);
  assert.deepEqual(said, [true, false, true, false]);
  off();
});
