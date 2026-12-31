// Test connection's words for a test that stopped short.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { failureText } from '../workspace/failure.ts';
import { probeWords, trustLabel, why } from './test-words.ts';

test('a test whose RDS broker redirect wasn’t followed says what failed after the broker, never the broker’s own fault', () => {
  const host = 'broker.corp.example:3389';
  for (const [code, word] of [
    ['target_unsupported', 'no_session_hosts'],
    ['target_unsupported', 'unnamed_session_host'],
    ['target_denied', 'unlisted_session_host'],
    ['certificate_mismatch', 'session_host_pin'],
    ['target_protocol', 'redirected_again'],
  ] as const) {
    const said = why(code, host, word);
    // The session page's words for an admin: the cause after the broker, and where to fix it.
    assert.equal(said, failureText(code, true, null, word));
    assert.match(said, /RDS broker/);
    assert.notEqual(said, why(code, host));
  }
  // The broker's own refusals keep their words: policy, its certificate.
  assert.match(why('target_denied', host), /destination policy/);
  assert.match(why('certificate_mismatch', host), /fetch it, check it and pin it again/);
  assert.equal(why('target_unsupported', host, 'legacy'), why('target_unsupported', host));
});

test('a vnc target whose CA checks its certificate is told of its CA, never to pin it again', () => {
  const host = 'vnc.lan:5900';
  const said = why('certificate_mismatch', host, null, 'ca');
  assert.match(said, /vnc\.lan:5900’s certificate isn’t one its CA signed for it/);
  assert.doesNotMatch(said, /pin/);
  // An ssh target's host CA keeps a certificate's words: a host key's mismatch is another code.
  assert.match(why('certificate_mismatch', host, null, 'pin'), /pin it again/);
});

test('a test’s trust step is an ssh host’s key, or a certificate: a Proxmox console’s terminal has no host key', () => {
  assert.equal(trustLabel('ssh', 'pin'), 'admin.test.trust.ssh');
  assert.equal(trustLabel('ssh', 'ca'), 'admin.test.trust.ssh');
  assert.equal(trustLabel('ssh', 'none'), 'admin.test.trust.cert');
  assert.equal(trustLabel('vnc', null), 'admin.test.trust.cert');
  assert.equal(trustLabel('rdp', null), 'admin.test.trust.cert');
});

test('an rdp test’s report says what a session gets: the pipeline’s version, video, codecs and frame rate', () => {
  const probe = { gfx: '10.7', legacy: false, avc: true, h264: true, codecs: { avc420: 12, clearcodec: 3 }, frames: 40, fps_max: 1, seconds: 5, ended: 'time', stored: null };
  assert.deepEqual(probeWords(probe), {
    gfx: 'Graphics pipeline 10.7',
    video: 'Allowed, and the host sent H.264',
    codecs: 'avc420 (12), clearcodec (3)',
    rate: 'At most 1 frame in a second (40 in 5 s)',
  });
  assert.equal(probeWords({ ...probe, h264: false }).video, 'Allowed, but the host sent no H.264 while it was watched');
  assert.equal(probeWords({ ...probe, avc: false, h264: false }).video, 'Declined by the host');
  assert.equal(probeWords({ ...probe, codecs: {}, fps_max: 0, frames: 0 }).codecs, 'None while it was watched');
  // A legacy host has no pipeline, so no video row.
  const legacy = probeWords({ ...probe, gfx: null, legacy: true, avc: null, h264: null, codecs: { planar: 9 } });
  assert.equal(legacy.video, null);
  assert.match(legacy.gfx ?? '', /^No graphics pipeline/);
  assert.equal(probeWords({ ...probe, gfx: null, avc: null, h264: null }).gfx, 'The host confirmed no graphics pipeline');
  // A host that ended the session while it was watched: its frames were counted, but what it
  // confirmed and sent wasn't learnt, so those rows aren't shown (the page says it ended).
  const closed = probeWords({ ...probe, gfx: null, avc: null, h264: null, codecs: {}, ended: 'target_closed', seconds: 2.5 });
  assert.equal(closed.gfx, null);
  assert.equal(closed.codecs, null);
  assert.equal(closed.rate, 'At most 1 frame in a second (40 in 2.5 s)');
});

test("an ssh host's sshd that refuses the credentials is told of the host's setup too", () => {
  const host = 'web-1.example.com:22';
  const said = why('auth_failed', host, null, 'pin', true);
  assert.match(said, /refused the credentials/);
  assert.match(said, /set up for Salsa’s sign-in/);
  assert.doesNotMatch(why('auth_failed', host, null, null), /set up for Salsa/);
});
