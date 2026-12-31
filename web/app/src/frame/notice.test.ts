// The iframe page's one line: what it says for each state of a session, and its one action.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { whyFramed } from './messages/en.ts';
import { lineFor } from './notice.ts';

test('a session that is open or asks for something has no line over it', () => {
  assert.equal(lineFor('open', null, true, true), null);
  assert.equal(lineFor('prompt', null, false, true), null);
});

test('a session on its way says so, with nothing to do', () => {
  assert.deepEqual(lineFor('idle', null, false, true), { text: 'Connecting…', action: null, busy: true, over: false });
  assert.deepEqual(lineFor('connecting', null, false, true), { text: 'Connecting…', action: null, busy: true, over: false });
  assert.deepEqual(lineFor('reconnecting', null, true, true), { text: 'Reconnecting…', action: null, busy: true, over: true });
});

test('an end after it was open is a plain end, with Reopen where the frame can open it again', () => {
  assert.deepEqual(lineFor('closed', null, true, true), { text: 'This session ended.', action: 'frame.reconnect', busy: false, over: true });
  // Whatever ended it: the code is the host's to read (`salsa:status`).
  assert.deepEqual(lineFor('error', 'adapter_failed', true, true), { text: 'This session ended.', action: 'frame.reconnect', busy: false, over: true });
  // A watched run's desktop ends with the run: nothing to open again.
  assert.deepEqual(lineFor('closed', null, true, false), { text: 'This session ended.', action: null, busy: false, over: true });
});

test('a session that never opened says why, with Try again', () => {
  const refused = lineFor('error', 'target_unreachable', false, true);
  assert.equal(refused?.text, 'Couldn’t connect: the target can’t be reached: it may be off or still starting. Try again shortly.');
  assert.equal(refused?.action, 'frame.retry');
  assert.equal(refused?.busy, false);
  // A code with no words of its own is named.
  assert.equal(lineFor('error', 'ticket_source', false, true)?.text, 'Couldn’t connect: it failed (ticket_source).');
  assert.equal(refused?.over, false, 'nothing was shown yet: the line stands on the plain box');
  // Closed before it opened, with no code: a plain end.
  assert.equal(lineFor('closed', null, false, true)?.text, 'This session ended.');
  // In a host's frame there is no sign-in to speak of: a target its backend may not open is unavailable.
  assert.equal(lineFor('error', 'forbidden', false, true, whyFramed)?.text, 'Couldn’t connect: it isn’t available to this page.');
  assert.equal(lineFor('error', 'unknown_target', false, true, whyFramed)?.text, 'Couldn’t connect: it isn’t available to this page.');
  assert.equal(lineFor('error', 'busy', false, true, whyFramed)?.text, 'Couldn’t connect: the server is busy. Try again shortly.');
});
