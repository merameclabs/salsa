import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { SessionState } from './net/protocol.ts';
import { leaseDetail } from './session.ts';

const open: SessionState = { status: 'open', target: 's-1', sessionId: 's-1', role: 'viewer' };

test("a watch's lease detail is its state and the agent's open request, as text", () => {
  // Not a watch of an agent's session: no lease.
  assert.equal(leaseDetail(open), null);
  assert.deepEqual(leaseDetail({ ...open, lease: 'agent' }), { state: 'agent', request: null });
  assert.deepEqual(leaseDetail({ ...open, lease: 'person', role: 'controller' }), { state: 'person', request: null });
  // The agent's request for a person comes with the lease that has it; its reason as it was sent.
  assert.deepEqual(leaseDetail({ ...open, lease: 'paused', leaseRequest: { kind: 'login', reason: '<b>Sign in</b>' } }), {
    state: 'paused',
    request: { kind: 'login', reason: '<b>Sign in</b>' },
  });
});
