import assert from 'node:assert/strict';
import { test } from 'node:test';

import { askAgentFocus, claimAgentFocus, forgetAgentFocus, onAgentFocusAsked } from './agent-focus.ts';

test("a run's Reply asks its target's tab for the agent panel's focus: once, and only that target's", () => {
  // A tab that opens after the request claims it, once.
  askAgentFocus('dev-ssh');
  assert.equal(claimAgentFocus('dev-vnc'), null);
  assert.deepEqual(claimAgentFocus('dev-ssh'), { run: null });
  assert.equal(claimAgentFocus('dev-ssh'), null);

  // An open tab hears it, and claims it.
  let heard = 0;
  const off = onAgentFocusAsked('dev-ssh', () => {
    if (claimAgentFocus('dev-ssh') !== null) heard += 1;
  });
  askAgentFocus('dev-vnc');
  assert.equal(heard, 0);
  askAgentFocus('dev-ssh');
  assert.equal(heard, 1);
  assert.equal(claimAgentFocus('dev-ssh'), null);
  off();
  askAgentFocus('dev-ssh');
  assert.equal(heard, 1);

  // One no tab took goes at the next navigation: a later plain open keeps the session's focus.
  forgetAgentFocus();
  assert.equal(claimAgentFocus('dev-ssh'), null);
  assert.equal(claimAgentFocus('dev-vnc'), null);
});

test('a request names the run its link was for, and the newest request wins', () => {
  // A sleeping run's Steps opens the panel on that run, not the target's newest.
  askAgentFocus('dev-ssh', 'ru-a');
  assert.deepEqual(claimAgentFocus('dev-ssh'), { run: 'ru-a' });
  askAgentFocus('dev-ssh', 'ru-a');
  askAgentFocus('dev-ssh', 'ru-b');
  assert.deepEqual(claimAgentFocus('dev-ssh'), { run: 'ru-b' });
  askAgentFocus('dev-ssh', 'ru-b');
  askAgentFocus('dev-ssh');
  assert.deepEqual(claimAgentFocus('dev-ssh'), { run: null });
  forgetAgentFocus();
});
