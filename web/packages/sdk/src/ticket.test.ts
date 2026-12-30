// A page's ticket request as Salsa takes it (the Python SDK's tests/test_ticket.py, case for case).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { SalsaError } from './index.ts';
import { ticketBody } from './ticket.ts';

const jwk = { kty: 'EC', crv: 'P-256', x: 'x', y: 'y' };
const allowed = { user: 'alice@example.com', targets: ['desk-1'], watch: ['s-1'] };

test('each request of a page becomes its ticket body', () => {
  const who = { user: 'alice@example.com', jwk };
  assert.deepEqual(ticketBody({ kind: 'open', target: 'desk-1', jwk }, allowed), { target: 'desk-1', ...who });
  assert.deepEqual(ticketBody({ kind: 'resume', session: 's-2', viewer: 'v-1', jwk }, allowed), { resume: 's-2', viewer: 'v-1', ...who });
  assert.deepEqual(ticketBody({ kind: 'join', session: 's-1', jwk }, { ...allowed, role: 'ops' }), { view: 's-1', role: 'ops', ...who });
});

test('a session its user may take over is watched with control, over a drop too', () => {
  const who = { user: 'alice@example.com', jwk, control: true };
  const taking = { user: 'alice@example.com', targets: [], takeOver: ['s-3'] };
  assert.deepEqual(ticketBody({ kind: 'join', session: 's-3', jwk }, taking), { view: 's-3', ...who });
  assert.deepEqual(ticketBody({ kind: 'resume', session: 's-3', viewer: 'v-1', jwk }, taking), { resume: 's-3', viewer: 'v-1', ...who });
  assert.throws(() => ticketBody({ kind: 'join', session: 's-1', jwk }, taking), /no such session/);
});

test('what the page does not offer is refused', () => {
  for (const [request, code] of [
    [{ kind: 'open', target: 'desk-2', jwk }, 'forbidden'],
    [{ kind: 'open', jwk }, 'forbidden'],
    [{ kind: 'join', session: 's-2', jwk }, 'forbidden'],
    [{ kind: 'view' }, 'invalid_request'],
    [null, 'invalid_request'],
  ] as const) {
    assert.throws(
      () => ticketBody(request, allowed),
      (e) => e instanceof SalsaError && e.code === code,
    );
  }
});
