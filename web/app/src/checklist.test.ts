// The checklist on home.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Role } from '@salsa/api';

import { forMe, itemsDone, open } from './checklist.ts';

function role(name: string, admin: boolean, emails: string[], targets: string[]): Role {
  return { role: name, admin, kind: admin ? 'admin' : null, emails, email_count: emails.length, principals: [], principal_count: 0, targets, target_count: targets.length };
}

test("the checklist marks each item done from the server's answers", () => {
  // A new server: no target, no LLM provider, and only the first admin's role.
  const fresh = itemsDone({ targets: { items: [] }, providers: { items: [] }, roles: { items: [role('admin', true, ['root@example.test'], [])] } });
  assert.deepEqual(fresh, { target: false, provider: false, people: false });
  assert.equal(open(fresh), true);

  // A target and no provider; ops admits targets but nobody holds it yet.
  const demo = itemsDone({
    targets: { items: [{}] },
    providers: { items: [] },
    roles: { items: [role('admin', true, ['root@example.test'], []), role('ops', false, [], ['dev-ssh'])] },
  });
  assert.deepEqual(demo, { target: true, provider: false, people: false });

  // An admin role with a target doesn't count, nor a role with an email and no target, nor one a
  // principal alone holds.
  for (const roles of [
    [role('admin', true, ['root@example.test'], ['dev-ssh'])],
    [role('ops', false, ['alice@example.test'], [])],
    [{ role: 'ci', admin: false, kind: null, emails: [], email_count: 0, principals: ['ci-bot'], principal_count: 1, targets: ['dev-ssh'], target_count: 1 }],
  ]) {
    assert.equal(itemsDone({ targets: { items: [{}] }, providers: { items: [{}] }, roles: { items: roles } }).people, false);
  }

  // alice given ops: every item done, and the checklist no longer shows.
  const done = itemsDone({
    targets: { items: [{}] },
    providers: { items: [{}] },
    roles: { items: [role('admin', true, ['root@example.test'], []), role('ops', false, ['alice@example.test'], ['dev-ssh'])] },
  });
  assert.deepEqual(done, { target: true, provider: true, people: true });
  assert.equal(open(done), false);

  // Only for an admin who signed in, on a browser that didn't hide it.
  assert.equal(forMe({ admin: true, kind: 'user' }, null), true);
  assert.equal(forMe({ admin: true, kind: 'user' }, '0'), true);
  assert.equal(forMe({ admin: true, kind: 'user' }, '1'), false);
  assert.equal(forMe({ admin: false, kind: 'user' }, null), false);
  assert.equal(forMe({ admin: true, kind: 'dev' }, null), false);
});
