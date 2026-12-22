// @salsa/sdk's `Desktop`: the step, call_id, a held act, a stale one, the lease, a stop part-way,
// and `actAll`'s split (sdk/python/tests/test_desktop.py's, in TypeScript).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type Action, type Desktop, type Salsa, SalsaError, planActs } from './index.ts';
import { FakeSalsa, HANDLE, JPEG, ToolError, desktopServer, observation, picture, scratch, stopActs, writeAgent } from './fake-salsa.ts';

async function open(fake: FakeSalsa, options: Parameters<Salsa['openDesktop']>[1] = {}): Promise<Desktop> {
  desktopServer(fake);
  const salsa = await fake.salsa(writeAgent(scratch()));
  return await salsa.openDesktop('fake', options);
}

async function rejection(promise: Promise<unknown>): Promise<SalsaError> {
  try {
    await promise;
  } catch (e) {
    assert.ok(e instanceof SalsaError, `${String(e)} is a SalsaError`);
    return e;
  }
  assert.fail('it resolved');
}

const split = (actions: Action[]): Action[][] => planActs(actions).map(([part]) => part);
const click = (i = 1): Action => ({ type: 'click', x: i, y: i });
const clicks = (n: number): Action[] => Array.from({ length: n }, (_, i) => click(i));

test('acts carry the step and call_id', async () => {
  const fake = new FakeSalsa();
  const d = await open(fake, { image: { width: 1366, height: 768 }, runId: 'r1' });
  const opened = fake.toolCalls('session_open')[0]!;
  assert.deepEqual(opened.image, { width: 1366, height: 768 });
  assert.equal(opened.run_id, 'r1');
  assert.match(String(opened.open_key), /^salsa-sdk-[0-9a-f]{16}$/);
  assert.equal(d.handle, HANDLE);
  assert.equal(d.step, '0.1.0');
  assert.deepEqual(d.imageSize, { width: 1365, height: 768 });
  assert.deepEqual(d.last?.data, picture());
  const out = await d.act([click(2)], { callId: 'toolu_1' });
  const first = fake.toolCalls('act')[0]!;
  assert.deepEqual(first, { handle: HANDLE, run_id: 'r1', actions: [click(2)], space: 'image', step: '0.1.0', call_id: 'toolu_1', return: 'screenshot' });
  assert.equal(out.status, 'ran');
  assert.equal(out.ranActions, 1);
  assert.equal(out.screenshot?.width, 1365);
  assert.equal(out.screenshot?.mimeType, 'image/png');
  assert.equal(out.screenshot?.base64(), Buffer.from(picture(1)).toString('base64'));
  assert.equal(d.step, '0.2.1');
  await d.act([{ type: 'key', keys: 'Tab' }], { screenshot: false });
  const second = fake.toolCalls('act')[1]!;
  assert.equal(second.step, '0.2.1');
  assert.ok(!('call_id' in second));
  assert.equal(second.return, 'none');
  assert.equal(d.step, '0.3.2');
  const shot = await d.screenshot();
  assert.equal(fake.toolCalls('observe').at(-1)!.space, 'image');
  assert.equal(shot.width, 1365);
  const zoom = await d.screenshot({ x: 10, y: 20, width: 30, height: 40 });
  assert.deepEqual(fake.toolCalls('observe').at(-1)!.region, { x: 10, y: 20, width: 30, height: 40 });
  assert.equal(zoom.width, 30);
  assert.deepEqual(d.imageSize, { width: 1365, height: 768 });
  await d.close();
  assert.deepEqual(fake.toolCalls('session_close'), [{ handle: HANDLE }]);

  // A target that isn't a desktop: refused, and its session closed.
  fake.tools.session_open = () => ({ handle: HANDLE, target: 'dev-ssh', step: '0.1.0' });
  const salsa = await fake.salsa(writeAgent(scratch()));
  const e = await rejection(salsa.openDesktop('dev-ssh'));
  assert.equal(e.code, 'invalid_request');
  assert.match(e.detail, /isn't a desktop/);
  assert.equal(fake.toolCalls('session_close').length, 2);
});

test('a screen over max_bytes as a PNG comes as a JPEG', async () => {
  const fake = new FakeSalsa();
  const d = await open(fake);
  const shot = await d.screenshot();
  assert.equal(shot.mimeType, 'image/png');
  assert.equal(fake.toolCalls('observe').at(-1)!.max_bytes, undefined);
  // A cap the PNG is over: the JPEG, and its type.
  const small = await d.screenshot(undefined, { maxBytes: 16384 });
  assert.equal(fake.toolCalls('observe').at(-1)!.max_bytes, 16384);
  assert.equal(small.mimeType, 'image/jpeg');
  assert.deepEqual(small.data, JPEG);
  assert.equal(small.width, 1365);
  assert.equal(d.last, small);
  // A busy screen: every screen a JPEG, the open's and each act's too.
  const busy = new FakeSalsa();
  desktopServer(busy, 1365, 768, { jpeg: true });
  const b = await (await busy.salsa(writeAgent(scratch()))).openDesktop('fake');
  assert.equal(b.last?.mimeType, 'image/jpeg');
  const out = await b.act([click(2)]);
  assert.equal(out.screenshot?.mimeType, 'image/jpeg');
  assert.equal(out.screenshot?.base64(), Buffer.from(JPEG).toString('base64'));
  assert.match(String(out.screenshot?.base64()), /^\/9j\//);
});

test('held acts wait for a decision and run once', async () => {
  const fake = new FakeSalsa();
  const seen: Record<string, unknown>[] = [];
  const d = await open(fake, { onApproval: (a) => seen.push(a) });
  const ran = fake.tools.act!;
  const approval = { id: 'ap-1', url: 'https://x/approve', expires_at: '2999-01-01T00:00:00Z' };
  let held = 0;
  fake.tools.act = (args) => {
    if (held === 0) {
      held += 1;
      throw new ToolError({ code: 'approval_required', approval, retryable: true });
    }
    return ran(args);
  };
  const events = ['timeout', 'timeout', 'approval_decided'];
  fake.tools.wait_event = (a) => ({ event: events.shift(), approval: { id: a.approval_id } });
  const checks = [{ id: 'cu_sc_1', code: 'malicious_instructions', message: 'careful' }];
  const out = await d.act([click()], { callId: 'c1', modelSafety: checks, justification: 'why' });
  assert.deepEqual(seen, [approval]);
  const waits = fake.toolCalls('wait_event');
  assert.deepEqual(waits, Array(3).fill({ handle: HANDLE, approval_id: 'ap-1', timeout_ms: 25000 }));
  const acts = fake.toolCalls('act');
  assert.equal(acts.length, 2);
  assert.deepEqual(acts[0], acts[1]);
  assert.deepEqual(acts[0]!.model_safety, checks);
  assert.equal(acts[0]!.justification, 'why');
  assert.equal(out.status, 'ran');
  assert.deepEqual(out.acknowledged, [{ id: 'cu_sc_1' }]);

  // Declined: the same call again answers policy_denied, which rejects.
  fake.tools.act = () => {
    if (held === 1) {
      held += 1;
      throw new ToolError({ code: 'approval_required', approval });
    }
    throw new ToolError({ code: 'policy_denied', message: 'declined' });
  };
  fake.tools.wait_event = () => ({ event: 'approval_decided' });
  const e = await rejection(d.act([click()], { callId: 'c2', modelSafety: checks }));
  assert.equal(e.code, 'policy_denied');
  assert.equal(fake.toolCalls('act').length, 4);
});

test('stale acts return the new screen', async () => {
  const fake = new FakeSalsa();
  const d = await open(fake);
  const shot = picture(9);
  fake.tools.act = () => {
    throw new ToolError({ code: 'stale_observation', step: '0.5.0', observation: observation(1365, 768, 5) }, shot);
  };
  const out = await d.act([click(3)], { callId: 'c1' });
  assert.equal(out.status, 'stale');
  assert.deepEqual(out.screenshot?.data, shot);
  assert.equal(out.screenshot?.frame, 5);
  assert.equal(d.step, '0.5.0');
  assert.equal(fake.toolCalls('act').length, 1);
  assert.equal(fake.toolCalls('observe').length, 0);
  // No step in the error: an observe gives the step and the screen.
  fake.tools.act = () => {
    throw new ToolError({ code: 'stale_observation' });
  };
  const bare = await d.act([click(3)]);
  assert.equal(bare.status, 'stale');
  assert.equal(fake.toolCalls('observe').length, 1);
  assert.equal(d.step, '0.1.0'); // the scripted observe's
  assert.equal(fake.toolCalls('act').length, 2);
});

test('a take-over waits for the hand-back', async () => {
  const back = picture(7);
  for (const code of ['paused', 'control_revoked']) {
    const fake = new FakeSalsa();
    const seen: Record<string, unknown>[] = [];
    const d = await open(fake, { onLeaseWait: (x) => seen.push(x) });
    fake.tools.act = () => {
      throw new ToolError({ code, lease: { state: 'human' } });
    };
    const events = ['timeout', 'lease_returned'];
    fake.tools.wait_event = () =>
      events.shift() === 'timeout'
        ? { event: 'timeout' }
        : [{ event: 'lease_returned', step: '0.9.0', observation: observation(1365, 768, 9), human_activity: { by: 'dev', key_presses: 2 } }, back];
    const out = await d.act([{ type: 'type', text: 'x' }], { callId: 'c1' });
    assert.deepEqual(seen, [{ code, lease: { state: 'human' } }]);
    assert.equal(out.status, 'lease_returned');
    assert.deepEqual(out.screenshot?.data, back);
    assert.deepEqual(out.humanActivity, { by: 'dev', key_presses: 2 });
    assert.equal(d.step, '0.9.0');
    assert.deepEqual(fake.toolCalls('wait_event'), Array(2).fill({ handle: HANDLE, timeout_ms: 25000 }));
    assert.equal(fake.toolCalls('act').length, 1); // never sent again
  }
  // leaseWaitMs: the original error once it passes.
  const fake = new FakeSalsa();
  const d = await open(fake, { leaseWaitMs: 0 });
  fake.tools.act = () => {
    throw new ToolError({ code: 'control_revoked' });
  };
  fake.tools.wait_event = () => ({ event: 'timeout' });
  assert.equal((await rejection(d.act([{ type: 'type', text: 'x' }]))).code, 'control_revoked');
});

test('long turns split within the act limits', async () => {
  const seventy = clicks(70);
  const parts = split(seventy);
  assert.deepEqual(
    parts.map((p) => p.length),
    [32, 32, 6],
  );
  assert.deepEqual(parts.flat(), seventy);
  assert.deepEqual(split([{ type: 'wait', ms: 24_000 }]), [
    [
      { type: 'wait', ms: 10_000 },
      { type: 'wait', ms: 10_000 },
      { type: 'wait', ms: 4_000 },
    ],
  ]);
  const long = split([
    { type: 'wait', ms: 20_000 },
    { type: 'wait', ms: 9_000 },
  ]);
  assert.deepEqual(
    long.map((p) => p.reduce((sum, a) => sum + Number(a.ms), 0)),
    [20_000, 9_000],
  );
  const typed = split([{ type: 'type', text: 'x'.repeat(9000) }]);
  assert.equal(typed.length, 1);
  assert.deepEqual(
    typed[0]!.map((a) => String(a.text).length),
    [4096, 4096, 808],
  );
  const drag: Action = { type: 'drag', path: Array(64).fill({ x: 0, y: 0 }), dwell_ms: 300 };
  assert.deepEqual(
    split([drag, drag]).map((p) => p.length),
    [1, 1],
  );

  // No act ends while a key or a button is held (Salsa releases what an act holds at its end).
  const key: Action = { type: 'key', keys: 'a' };
  const shifted: Action[] = [{ type: 'key_down', key: 'shift' }, click(), { type: 'key_up', key: 'shift' }];
  assert.deepEqual(split([...Array(31).fill(key), ...shifted]), [Array(31).fill(key), shifted]);
  const hold: Action[] = [{ type: 'key_down', key: 'a' }, { type: 'wait', ms: 20_000 }, { type: 'key_up', key: 'a' }];
  assert.deepEqual(
    split([{ type: 'wait', ms: 10_000 }, ...hold]).map((p) => p.map((a) => a.type)),
    [['wait'], ['key_down', 'wait', 'wait', 'key_up']],
  );
  const pressed: Action[] = [{ type: 'down', button: 'left' }, ...Array.from({ length: 5 }, (_, i) => ({ type: 'move', x: i, y: i })), { type: 'up' }];
  assert.deepEqual(split([...Array(30).fill(click()), ...pressed]), [Array(30).fill(click()), pressed]);
  const upper: Action[] = [{ type: 'key_down', key: 'Shift' }, click(), { type: 'key_up', key: 'shift' }];
  assert.deepEqual(split([...Array(31).fill(click()), ...upper]), [Array(31).fill(click()), upper]);
  const tail: Action[] = [{ type: 'down', button: 'left' }, click()];
  assert.deepEqual(split([...Array(31).fill(click()), ...tail]), [Array(31).fill(click()), tail]);
  assert.deepEqual(
    split([...Array(31).fill(click()), { type: 'type', text: 'x'.repeat(5000) }]).map((p) => p.length),
    [31, 2],
  );

  const fake = new FakeSalsa();
  const d = await open(fake);
  // What can't fit one act is refused, unsent.
  for (const tooBig of [
    [{ type: 'key_down', key: 'shift' }, ...Array(32).fill(click()), { type: 'key_up', key: 'shift' }],
    [
      { type: 'key_down', key: 'a' },
      { type: 'wait', ms: 26_000 },
    ],
    [{ type: 'type', text: 'x'.repeat(33 * 4096) }],
  ] as Action[][]) {
    const e = await rejection(d.actAll(tooBig, { callId: 'c' }));
    assert.equal(e.code, 'invalid_request');
    assert.equal(e.ranActions, 0);
  }
  assert.equal(fake.toolCalls('act').length, 0);

  const out = await d.actAll(seventy, { callId: 'toolu_9' });
  const acts = fake.toolCalls('act');
  assert.deepEqual(
    acts.map((a) => a.call_id),
    ['toolu_9.0', 'toolu_9.1', 'toolu_9.2'],
  );
  assert.deepEqual(
    acts.map((a) => a.return),
    ['none', 'none', 'screenshot'],
  );
  assert.deepEqual(
    acts.map((a) => a.step),
    ['0.1.0', '0.2.1', '0.3.2'],
  );
  assert.equal(out.status, 'ran');
  assert.equal(out.ranActions, 70);
  assert.notEqual(out.screenshot, null);
  fake.calls.length = 0;
  assert.equal((await d.actAll(seventy.slice(0, 3))).ranActions, 3);
  assert.equal(fake.toolCalls('act').length, 1);
  assert.ok(!('call_id' in fake.toolCalls('act')[0]!));

  // The first act that doesn't run ends the run, and says how much ran.
  const ran = fake.tools.act!;
  let n = 0;
  const second = (code: string) => (args: Record<string, unknown>) => {
    n += 1;
    if (n === 2) {
      if (code === 'stale_observation') throw new ToolError({ code, step: '0.7.0', observation: observation() }, picture());
      throw new ToolError({ code, message: 'no' });
    }
    return ran(args);
  };
  fake.calls.length = 0;
  fake.tools.act = second('stale_observation');
  const stale = await d.actAll(seventy, { callId: 'c' });
  assert.equal(stale.status, 'stale');
  assert.equal(stale.ranActions, 32);
  assert.equal(fake.toolCalls('act').length, 2);
  // A long wait divided across acts doesn't count until all of it ran.
  n = 0;
  const waited = await d.actAll([click(), { type: 'wait', ms: 40_000 }]);
  assert.deepEqual([waited.status, waited.ranActions], ['stale', 1]);
  // A refusal after the first act carries what ran before it.
  n = 0;
  fake.tools.act = second('out_of_bounds');
  const e = await rejection(d.actAll(seventy));
  assert.deepEqual([e.code, e.ranActions], ['out_of_bounds', 32]);
});

test('an act Salsa stopped part-way says what ran and why', async () => {
  const fake = new FakeSalsa();
  const d = await open(fake);
  const ran = fake.tools.act!;
  const turn: Action[] = [click(), { type: 'wait', ms: 2000 }, { type: 'key', keys: 'ctrl+Return' }];
  for (const send of [(a: Action[]) => d.act(a), (a: Action[]) => d.actAll(a)]) {
    fake.tools.act = ran;
    stopActs(fake, 2, 1, 'held by confirm-submit');
    const out = await send(turn);
    assert.equal(out.status, 'stopped');
    assert.equal(out.stopped, 'held by confirm-submit');
    assert.equal(out.ranActions, 2);
    assert.notEqual(out.screenshot, null);
  }
  // One act whose wait over 10 s went as two: the caller's wait ran only once both did.
  for (const [at, done] of [
    [2, 1],
    [3, 2],
  ] as const) {
    fake.tools.act = ran;
    stopActs(fake, at);
    const out = await d.actAll([turn[0]!, { type: 'wait', ms: 15_000 }, turn[2]!]);
    assert.deepEqual([out.status, out.ranActions], ['stopped', done]);
  }
  fake.tools.act = ran;
  stopActs(fake, 0);
  assert.equal((await d.actAll(turn)).ranActions, 0);
  // Consecutive acts: the second stops after 3 of its actions; no third is sent, and the screen
  // is the one now, since only the last act would have returned it.
  fake.tools.act = ran;
  stopActs(fake, 3, 2);
  fake.calls.length = 0;
  const out = await d.actAll(clicks(70));
  assert.equal(fake.toolCalls('act').length, 2);
  assert.equal(fake.toolCalls('observe').length, 1);
  assert.deepEqual([out.status, out.ranActions], ['stopped', 35]);
  assert.notEqual(out.screenshot, null);
});

test('the default approval line names the approval', async (t) => {
  const fake = new FakeSalsa();
  const d = await open(fake);
  const written: string[] = [];
  t.mock.method(process.stderr, 'write', (text: string) => {
    written.push(text);
    return true;
  });
  d.onApproval({ id: 'ap-1', url: 'https://h/ap' });
  t.mock.restoreAll();
  assert.deepEqual(written, ["Salsa holds this action for a person's confirmation: https://h/ap\n"]);
});
