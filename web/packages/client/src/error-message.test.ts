// The `error` event's message: what its code says, and for a certificate the target presented
// (`certificate_mismatch`), that certificate's SHA-256, for its admin to pin. A
// `target_unsupported`'s says why, when the server named it (`legacy` or `drawing`), as does a
// `target_unreachable`'s (`waiting`: a computer an enrolment key enrolled waits for an admin). The
// event carries each of those as a field of its own too (`presented`, `unsupported`,
// `unreachable`), and an RDS broker's redirect that wasn't followed as its `redirect`, a Proxmox
// console that didn't open as its `proxmox`: the app reads the fields (web/app/src/workspace/
// failure.ts's whyIn), not the message, whose words its build leaves out (`__SALSA_CLIENT_WORDS__`).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { errorDetail, messageFor } from './session.ts';

test("an error's message says its code, and a certificate_mismatch's names the certificate presented", () => {
  const sha = '0123456789abcdef'.repeat(4);
  assert.equal(messageFor('busy'), 'The server is busy');
  assert.equal(messageFor('brand_new'), 'The session failed: brand_new');
  assert.equal(messageFor('certificate_mismatch'), "The target's certificate isn't the one pinned for it, or none is pinned");
  assert.equal(
    messageFor('certificate_mismatch', sha),
    `The target's certificate isn't the one pinned for it, or none is pinned: it presented the certificate SHA-256 ${sha}`,
  );
});

test("a target_unsupported's message says why, when the server named it", () => {
  const said = "The target's remote desktop server offers something Salsa doesn't speak";
  assert.equal(messageFor('target_unsupported'), said);
  assert.equal(
    messageFor('target_unsupported', 'legacy'),
    `${said}: its remote desktop server draws without the graphics pipeline, which only a full session shows`,
  );
  assert.equal(messageFor('target_unsupported', 'drawing'), `${said}: its remote desktop server draws the screen in a way Salsa doesn't show yet`);
  // A word it doesn't know, or one of Object's, says nothing more.
  assert.equal(messageFor('target_unsupported', 'toString'), said);
  assert.equal(messageFor('target_unsupported', 'brand_new'), said);
});

test("a target_unreachable's message says that its computer waits for an admin, when the server said so", () => {
  const said = "The target can't be reached";
  assert.equal(messageFor('target_unreachable'), said);
  assert.equal(messageFor('target_unreachable', 'waiting'), `${said}: it waits for an administrator to admit it`);
  assert.equal(messageFor('target_unreachable', 'offline'), `${said}: its Salsa client isn't connected`);
  assert.equal(messageFor('target_unreachable', 'toString'), said);
  assert.equal(messageFor('target_unreachable', 'legacy'), said);
});

test("a failed session's error event carries its redirect's word, beside the message", () => {
  const failed = { status: 'error', target: 'farm', error: 'target_denied' } as const;
  assert.deepEqual(errorDetail('target_denied', { ...failed, redirect: 'unlisted_session_host' }), {
    code: 'target_denied',
    message: messageFor('target_denied'),
    redirect: 'unlisted_session_host',
  });
  assert.deepEqual(errorDetail('target_denied', failed), { code: 'target_denied', message: messageFor('target_denied') });
  assert.deepEqual(errorDetail('busy', undefined), { code: 'busy', message: 'The server is busy' });
  // A certificate presented is still the message's, and a redirect's word never is.
  const sha = 'ab'.repeat(32);
  assert.deepEqual(errorDetail('certificate_mismatch', { ...failed, error: 'certificate_mismatch', presented: sha }).message, messageFor('certificate_mismatch', sha));
  const pin = errorDetail('certificate_mismatch', { ...failed, error: 'certificate_mismatch', redirect: 'session_host_pin' });
  assert.deepEqual(pin, { code: 'certificate_mismatch', message: messageFor('certificate_mismatch'), redirect: 'session_host_pin' });
});

test("a failed session's error event carries its Proxmox console's word, beside the message", () => {
  const failed = { status: 'error', target: 'pve-vm', error: 'target_unreachable' } as const;
  assert.deepEqual(errorDetail('target_unreachable', { ...failed, proxmox: 'proxmox_not_running' }), {
    code: 'target_unreachable',
    message: messageFor('target_unreachable'),
    proxmox: 'proxmox_not_running',
  });
  assert.deepEqual(errorDetail('auth_failed', { ...failed, error: 'auth_failed', proxmox: 'proxmox_token' }), {
    code: 'auth_failed',
    message: messageFor('auth_failed'),
    proxmox: 'proxmox_token',
  });
});

test("a failed session's error event carries the certificate presented and why its target failed, as fields", () => {
  const failed = { status: 'error', target: 'farm' } as const;
  const sha = 'cd'.repeat(32);
  assert.deepEqual(errorDetail('certificate_mismatch', { ...failed, error: 'certificate_mismatch', presented: sha }), {
    code: 'certificate_mismatch',
    message: messageFor('certificate_mismatch', sha),
    presented: sha,
  });
  assert.deepEqual(errorDetail('target_unsupported', { ...failed, error: 'target_unsupported', unsupported: 'legacy' }), {
    code: 'target_unsupported',
    message: messageFor('target_unsupported', 'legacy'),
    unsupported: 'legacy',
  });
  assert.deepEqual(errorDetail('target_unreachable', { ...failed, error: 'target_unreachable', unreachable: 'waiting' }), {
    code: 'target_unreachable',
    message: messageFor('target_unreachable', 'waiting'),
    unreachable: 'waiting',
  });
});
