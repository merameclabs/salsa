// Step-up's wrapper: a call the server refuses with `step_up_required` is sent
// again once the person stepped up, once for every call that waits at once; else it fails as it was.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ApiError } from '@salsa/api';

import { toldByName } from './api-by-name.ts';
import { type StepUpFor, askStepUp, onStepUp, onStepUpDeclined, stepUpRequired, withStepUp } from './step-up.ts';

const refusal = () => new ApiError(403, 'step_up_required', 'confirm it’s you', false, null);

/** An API whose `put` is refused `refusals` times, then answers its argument; and its calls. */
function fake(refusals: number) {
  const calls: string[] = [];
  let left = refusals;
  const api = {
    put(name: string): Promise<string> {
      calls.push(name);
      if (left > 0) {
        left -= 1;
        return Promise.reject(refusal());
      }
      return Promise.resolve(`put ${name}`);
    },
    other(): Promise<never> {
      return Promise.reject(new ApiError(403, 'forbidden', 'no', false, null));
    },
    plain(): number {
      return 7;
    },
  };
  return { api: withStepUp(api), calls };
}

test('a refused call is sent again after a step-up, and fails as it was without one', async () => {
  let asked = 0;
  let answer = true;
  const off = onStepUp(() => {
    asked += 1;
    return Promise.resolve(answer);
  });
  try {
    const { api, calls } = fake(1);
    assert.equal(await api.put('policy'), 'put policy');
    assert.deepEqual(calls, ['policy', 'policy']);
    assert.equal(asked, 1);

    // Cancelled: the refusal, and no second call.
    answer = false;
    const cancelled = fake(1);
    await assert.rejects(cancelled.api.put('secret'), (e: unknown) => stepUpRequired(e));
    assert.deepEqual(cancelled.calls, ['secret']);

    // Refused again after the step-up: asked once only, then the refusal.
    answer = true;
    asked = 0;
    const twice = fake(2);
    await assert.rejects(twice.api.put('user'), (e: unknown) => stepUpRequired(e));
    assert.equal(asked, 1);

    // Another refusal isn't asked about; a method that isn't a promise's is as it was.
    asked = 0;
    await assert.rejects(fake(0).api.other(), (e: unknown) => e instanceof ApiError && e.code === 'forbidden');
    assert.equal(fake(0).api.plain(), 7);
    assert.equal(asked, 0);
  } finally {
    off();
  }
});

test('calls refused at once share one ask', async () => {
  let asked = 0;
  let open: (stepped: boolean) => void = () => {};
  const off = onStepUp(() => {
    asked += 1;
    return new Promise<boolean>((resolve) => {
      open = resolve;
    });
  });
  try {
    const one = fake(1);
    const two = fake(1);
    const both = Promise.all([one.api.put('a'), two.api.put('b')]);
    await new Promise((resolve) => setTimeout(resolve, 0));
    open(true);
    assert.deepEqual(await both, ['put a', 'put b']);
    assert.equal(asked, 1);
  } finally {
    off();
  }
});

test('without the dialog, a refusal fails as it was', async () => {
  await assert.rejects(fake(1).api.put('x'), (e: unknown) => stepUpRequired(e));
});

// Step-up for recordings and live monitoring: the ask says what the passkey is for, by the call
// that was refused, and whoever follows the declines is told of each.
test('an ask says what it is for, and a decline is told to who follows them', async () => {
  const asked: StepUpFor[] = [];
  let answer = false;
  const off = onStepUp((what) => {
    asked.push(what);
    return Promise.resolve(answer);
  });
  const declined: StepUpFor[] = [];
  const stop = onStepUpDeclined((what) => declined.push(what));
  try {
    const refused = () => Promise.reject(refusal());
    const api = withStepUp({ recordingCast: refused, recordingVideo: refused, launchCreate: refused, adminPolicyPut: refused });
    for (const call of [api.recordingCast, api.recordingVideo, api.launchCreate, api.adminPolicyPut]) {
      await assert.rejects(call(), (e: unknown) => stepUpRequired(e));
    }
    assert.deepEqual(asked, ['recording', 'recording', 'watch', 'change']);
    assert.deepEqual(declined, asked);
    // An ask of the caller's own (Live's screens): declined, then given, which no one is told.
    assert.equal(await askStepUp('screens'), false);
    assert.deepEqual(declined, [...asked.slice(0, 4), 'screens']);
    answer = true;
    assert.equal(await askStepUp('screens'), true);
    assert.equal(declined.length, 5);
    // No longer followed.
    stop();
    answer = false;
    assert.equal(await askStepUp('recording'), false);
    assert.equal(declined.length, 5);
  } finally {
    stop();
    off();
  }
  // Without the dialog, no one is asked, and no one told.
  assert.equal(await askStepUp('watch'), false);
});

test('`failed` hears each failure its caller is given, and no refusal the step-up answered', async () => {
  const heard: unknown[] = [];
  const off = onStepUp(() => Promise.resolve(true));
  try {
    let refused = false;
    const gone = new ApiError(401, 'unauthenticated', 'sign in', false, null);
    const api = withStepUp(
      {
        put(): Promise<string> {
          if (refused) return Promise.resolve('put');
          refused = true;
          return Promise.reject(refusal());
        },
        me: (): Promise<never> => Promise.reject(gone),
      },
      (e) => heard.push(e),
    );
    assert.equal(await api.put(), 'put');
    assert.deepEqual(heard, []);
    await assert.rejects(api.me(), (e: unknown) => e === gone);
    assert.deepEqual(heard, [gone]);
  } finally {
    off();
  }
});

// The app's build names the API's methods short, but those api-by-name.ts holds
// (web/scripts/api-methods.ts): a short name says nothing, and its refused call is a change.
test("a method the build named short asks for a change; the launch and the recordings' keep their names", async () => {
  assert.ok(toldByName('launchCreate') && toldByName('recordingList') && toldByName('recordingCast'));
  assert.ok(!toldByName('adminPolicyPut') && !toldByName('a') && !toldByName('re') && !toldByName('bh'));
  const asked: StepUpFor[] = [];
  const off = onStepUp((what) => {
    asked.push(what);
    return Promise.resolve(false);
  });
  try {
    const refused = () => Promise.reject(refusal());
    const api = withStepUp({ a: refused, re: refused, bh: refused });
    for (const call of [api.a, api.re, api.bh]) await assert.rejects(call(), (e: unknown) => stepUpRequired(e));
    assert.deepEqual(asked, ['change', 'change', 'change']);
  } finally {
    off();
  }
});
