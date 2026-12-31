// A webhook's message, read as Salsa signs it (the Python SDK's tests/test_webhook.py, case for case).

import assert from 'node:assert/strict';
import { beforeEach, mock, test } from 'node:test';

import { SalsaError, readWebhook } from './index.ts';

const SECRET = 'whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw';
const BODY = '{"test": 2432232314}';
const AT = 1614265330;
// As crates/salsa-ledger/src/webhooks_tests.rs has it.
const HEADERS = {
  'webhook-id': 'msg_p5jXN8AQM9LWM0D4loKWxJek',
  'webhook-timestamp': String(AT),
  'webhook-signature': 'v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=',
};

const nowIs = (seconds: number): void => {
  mock.timers.reset();
  mock.timers.enable({ apis: ['Date'], now: seconds * 1000 });
};
beforeEach(() => nowIs(AT + 5));

test('a message Salsa signed is read', () => {
  const read = { test: 2432232314 } as unknown;
  assert.deepEqual(readWebhook(BODY, HEADERS, `${SECRET}\n`), read);
  assert.deepEqual(readWebhook(Buffer.from(BODY), new Headers(HEADERS), SECRET), read);
  // Another signature beside it: a secret being changed.
  assert.deepEqual(readWebhook(BODY, { ...HEADERS, 'webhook-signature': `v1,AAAA ${HEADERS['webhook-signature']}` }, SECRET), read);
});

test('one it did not sign is refused', () => {
  for (const [body, headers] of [
    [`${BODY} `, HEADERS],
    [BODY, { ...HEADERS, 'webhook-id': 'msg_2' }],
    [BODY, { ...HEADERS, 'webhook-timestamp': String(AT + 1) }],
    [BODY, { ...HEADERS, 'webhook-signature': 'v1,AAAA' }],
    [BODY, {}],
  ] as const) {
    assert.throws(
      () => readWebhook(body, headers, SECRET),
      (e) => e instanceof SalsaError && e.code === 'bad_signature' && e.status === 401,
    );
  }
});

test('an old one is refused', () => {
  nowIs(AT + 301);
  assert.throws(() => readWebhook(BODY, HEADERS, SECRET), /too far from now/);
  assert.deepEqual(readWebhook(BODY, HEADERS, SECRET, { toleranceMs: 600_000 }), { test: 2432232314 } as unknown);
});

test("a secret that isn't base64 is said so", () => {
  for (const secret of ['whsec_not base64!', 'whsec_\u00e9', 'whsec_abc', 'whsec_']) {
    assert.throws(
      () => readWebhook(BODY, HEADERS, secret),
      (e) => e instanceof SalsaError && e.code === 'invalid_request',
      secret,
    );
  }
});
