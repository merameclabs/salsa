// `Run`: a task started, followed, answered, and its result, on a scripted `/runs` (the Python
// SDK's tests/test_run.py, case for case).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { FakeSalsa, type Sent, scratch, writeAgent } from './fake-salsa.ts';
import { SalsaError } from './index.ts';

const ID = `ru-${'0'.repeat(24)}`;
const APPROVAL = `ap-${'1'.repeat(24)}`;
const NEXT = `ap-${'2'.repeat(24)}`;

type Json = Record<string, unknown>;
/** The run's changed members and its new events, or a response in place of an answer. */
type Step = [Json, [string, string, Json][]] | Response;

/** A run whose reads answer `steps` in turn. `posts` has what was sent, `reads` each read's query. */
class Script {
  steps: Step[];
  readonly posts: [string, unknown][] = [];
  /** Each start's key, undefined for one without. */
  readonly keys: unknown[] = [];
  starts: Response[] = [];
  readonly reads: Json[] = [];
  readonly answers: Record<string, Response> = {};
  readonly #run: Json = { id: ID, state: 'starting', answer: null, waiting: null, summary: null };
  readonly #events: Json[] = [];

  constructor(fake: FakeSalsa, ...steps: Step[]) {
    this.steps = steps;
    fake.rest = (sent) => this.#rest(sent);
  }

  #rest(sent: Sent): Response {
    const { pathname, searchParams } = new URL(sent.url);
    const path = pathname.replace('/api/v1/runs', '').replace(`/${ID}`, '');
    if (sent.method === 'POST') {
      const body = sent.body === '' ? null : JSON.parse(sent.body);
      if (path === '') {
        this.keys.push(body.start_key);
        delete body.start_key;
      }
      this.posts.push([path, body]);
      const started = path === '' ? this.starts.shift() : undefined;
      if (started !== undefined) return started;
      const answer = this.answers[path];
      if (answer !== undefined) return answer.clone();
      if (path === '/done') Object.assign(this.#run, { state: 'done', answer: null, summary: this.#run.answer });
      return Response.json(this.#run);
    }
    const said = this.answers[path];
    if (said !== undefined) return said.clone();
    this.reads.push(Object.fromEntries(searchParams));
    const step = searchParams.has('wait_ms') ? this.steps.shift() : undefined;
    if (step instanceof Response) return step;
    if (step !== undefined) {
      Object.assign(this.#run, step[0]);
      for (const [kind, text, detail] of step[1]) this.#events.push({ seq: this.#events.length, at: '2026-12-28T00:00:00Z', kind, text, detail });
    }
    const after = Number(searchParams.get('after') ?? -1);
    return Response.json({ run: this.#run, events: this.#events.filter((e) => (e.seq as number) > after), after });
  }
}

const ASKS: Step = [
  { state: 'asking', answer: 'Which one?' },
  [
    ['model', 'Which one?', {}],
    ['asking', '', {}],
  ],
];
const HOLDS: Step = [{ state: 'waiting', answer: null, waiting: APPROVAL }, [['confirmation', 'click Submit', { approval: APPROVAL }]]];
const ENDS: Step = [{ state: 'done', answer: null, waiting: null, summary: 'Filed it.' }, [['ended', 'Filed it.', { state: 'done' }]]];
const refusal = (status: number, code: string, retryable = false): Response => Response.json({ error: { code, message: 'no', retryable } }, { status });

/** The `SalsaError` that `promise` rejects with. */
async function refused(promise: Promise<unknown>): Promise<SalsaError> {
  const e = await promise.then(
    () => assert.fail('it resolved'),
    (e: unknown) => e,
  );
  assert.ok(e instanceof SalsaError, String(e));
  return e;
}

test('a question and a confirmation are answered, and the result returned', async () => {
  const fake = new FakeSalsa();
  const script = new Script(fake, ASKS, [{ state: 'running', answer: null }, []], HOLDS, ENDS);
  const heard: string[] = [];
  const run = await (await fake.salsa(writeAgent(scratch()))).startRun('File the report', { target: 'desk-1' });
  const result = await run.result({
    onQuestion: (text) => `${text} The second.`,
    onConfirmation: async (text) => text === 'click Submit',
    onEvent: (event) => void heard.push(event.kind),
  });
  assert.equal(result, 'Filed it.');
  assert.deepEqual([run.state, run.ended], ['done', true]);
  assert.deepEqual(heard, ['model', 'asking', 'confirmation', 'ended']);
  assert.deepEqual(script.posts, [
    ['', { target: 'desk-1', task: 'File the report' }],
    ['/messages', { text: 'Which one? The second.' }],
    [`/confirmations/${APPROVAL}`, { decision: 'confirm' }],
  ]);
});

test('what no handler answers rejects, and the run goes on', async () => {
  const fake = new FakeSalsa();
  const script = new Script(fake, ASKS, [{}, []], HOLDS, [{}, []], ENDS);
  const salsa = await fake.salsa(writeAgent(scratch()));
  const run = await salsa.startRun('File the report', { target: ['desk-1', 'web-1'], provider: 'claude' });
  const asked = await refused(run.result());
  assert.equal(asked.code, 'needs_reply');
  assert.match(asked.detail, /Which one\?$/);
  await run.reply('The second');
  const held = await refused(run.result({ onQuestion: () => 'again' }));
  assert.equal(held.code, 'needs_decision');
  assert.match(held.detail, /click Submit$/);
  await run.decline(String(held.data?.waiting));
  assert.equal(await run.result(), 'Filed it.');
  assert.deepEqual(script.posts[0]![1], { targets: ['desk-1', 'web-1'], task: 'File the report', provider: 'claude' });
  // What was answered isn't asked again.
  assert.deepEqual(script.posts.slice(1), [
    ['/messages', { text: 'The second' }],
    [`/confirmations/${APPROVAL}`, { decision: 'decline' }],
  ]);
});

test('a confirmation that is cut is decided on the whole of it', async () => {
  const fake = new FakeSalsa();
  const salsa = await fake.salsa(writeAgent(scratch()));
  const held: Step = [{ state: 'waiting', waiting: APPROVAL }, [['confirmation', 'file.write: /etc/x on desk-1', { approval: APPROVAL, cut: true }]]];
  const whole = 'file.write: /etc/x on desk-1\nwrites 19 bytes:\nPermitRootLogin yes';
  const path = `/confirmations/${APPROVAL}`;
  const heard: string[] = [];
  const onConfirmation = (text: string) => {
    heard.push(text);
    return false;
  };
  let script = new Script(fake, held, ENDS);
  script.answers[path] = Response.json({ approval: APPROVAL, text: whole });
  assert.equal(await (await salsa.startRun('x', { target: 'desk-1' })).result({ onConfirmation }), 'Filed it.');
  assert.deepEqual(heard, [whole]);
  // Gone before it was read: nothing is asked, and nothing decided.
  script = new Script(fake, held, ENDS);
  script.answers[path] = refusal(404, 'not_found');
  assert.equal(await (await salsa.startRun('x', { target: 'desk-1' })).result({ onConfirmation }), 'Filed it.');
  assert.deepEqual([heard, script.posts.length], [[whole], 1]);
});

const NO_KEY = (): Response =>
  Response.json(
    { code: 'invalid_request', status: 400, detail: 'the request breaks a rule', errors: [{ in: 'body', name: '/start_key', detail: "isn't a member of RunRequest" }] },
    { status: 400 },
  );
const GONE = (): Response => new Response('<html>', { status: 504 });

test('a start with no answer is sent again with its key', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const fake = new FakeSalsa();
  const salsa = await fake.salsa(writeAgent(scratch()));
  const script = new Script(fake);
  script.starts = [GONE(), refusal(503, 'busy', true)];
  const asked = salsa.startRun('x', { target: 't' });
  let done = false;
  void asked.finally(() => (done = true));
  while (!done) {
    await new Promise((next) => setImmediate(next));
    t.mock.timers.tick(1000);
  }
  assert.equal((await asked).id, ID);
  const [first] = script.keys;
  assert.match(String(first), /^salsa-sdk-[0-9a-f]{32}$/);
  assert.deepEqual(script.keys, [first, first, first]);
  assert.deepEqual(script.posts, Array(3).fill(['', { target: 't', task: 'x' }]));
  // Another start is another run: its key is its own. One's own key is sent as it is.
  await salsa.startRun('x', { target: 't' });
  await salsa.startRun('x', { target: 't', startKey: 'nightly-7' });
  assert.notEqual(script.keys[3], first);
  assert.equal(script.keys[4], 'nightly-7');
  // A refusal isn't sent again.
  script.starts = [refusal(409, 'precondition_failed')];
  assert.equal((await refused(salsa.startRun('x', { target: 't' }))).status, 409);
  assert.equal(script.keys.length, 6);
});

test('a server from before keys gets a start without one, unless one went unanswered', async (t) => {
  const fake = new FakeSalsa();
  const salsa = await fake.salsa(writeAgent(scratch()));
  const script = new Script(fake);
  script.starts = [NO_KEY()];
  assert.equal((await salsa.startRun('x', { target: 't' })).id, ID);
  assert.notEqual(script.keys[0], undefined);
  assert.deepEqual(script.keys.slice(1), [undefined]);
  // One's own key is never left out.
  script.starts = [NO_KEY()];
  assert.equal((await refused(salsa.startRun('x', { target: 't', startKey: 'nightly-7' }))).status, 400);
  // An earlier try may have started it: that one's failure is thrown, and nothing sent.
  t.mock.timers.enable({ apis: ['setTimeout'] });
  script.starts = [GONE(), NO_KEY()];
  const asked = refused(salsa.startRun('x', { target: 't' }));
  let done = false;
  void asked.finally(() => (done = true));
  while (!done) {
    await new Promise((next) => setImmediate(next));
    t.mock.timers.tick(1000);
  }
  assert.equal((await asked).status, 504);
  assert.equal(script.keys.length, 5);
});

test('a decision is for the action that was shown, whatever waits by then', async () => {
  const fake = new FakeSalsa();
  const holdsNext: Step = [{ waiting: NEXT }, [['confirmation', 'click Delete', { approval: NEXT }]]];
  const salsa = await fake.salsa(writeAgent(scratch()));
  // A loop of one's own, which has read of the second action by the time the first is decided.
  let script = new Script(fake, HOLDS, holdsNext);
  let run = await salsa.startRun('x', { target: 't' });
  const events = run.events();
  const { value: shown } = await events.next();
  await events.next();
  assert.equal(run.info.waiting, NEXT);
  await run.confirm(shown!);
  assert.deepEqual(script.posts.slice(1), [[`/confirmations/${APPROVAL}`, { decision: 'confirm' }]]);
  // And `result`, with a handler that reads on as it thinks.
  script = new Script(fake, HOLDS, holdsNext, [{}, []], ENDS);
  run = await salsa.startRun('x', { target: 't' });
  const asked: string[] = [];
  await run.result({
    onConfirmation: async (text) => {
      if (asked.push(text) === 1) await run.events().next();
      return text === 'click Submit';
    },
  });
  assert.deepEqual(asked, ['click Submit', 'click Delete']);
  assert.deepEqual(script.posts.slice(1), [
    [`/confirmations/${APPROVAL}`, { decision: 'confirm' }],
    [`/confirmations/${NEXT}`, { decision: 'decline' }],
  ]);
});

test('null takes what the agent said as the result', async () => {
  const fake = new FakeSalsa();
  const script = new Script(fake, ASKS);
  const run = await (await fake.salsa(writeAgent(scratch()))).startRun('Which?', { target: 't' });
  assert.equal(await run.result({ onQuestion: () => null }), 'Which one?');
  assert.equal(script.posts.at(-1)![0], '/done');
});

test('an answer too late is no failure', async () => {
  const fake = new FakeSalsa();
  const script = new Script(fake, HOLDS, ENDS);
  script.answers[`/confirmations/${APPROVAL}`] = refusal(412, 'stale');
  const run = await (await fake.salsa(writeAgent(scratch()))).startRun('x', { target: 't' });
  assert.equal(await run.result({ onConfirmation: () => true }), 'Filed it.');
});

test('reads go on after a failure that may pass, and end at one that will not', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const ticking = setInterval(() => t.mock.timers.tick(20_000), 1);
  try {
    const fake = new FakeSalsa();
    const salsa = await fake.salsa(writeAgent(scratch()));
    new Script(fake, refusal(503, 'busy', true), new Response('<html>', { status: 502 }), ENDS);
    assert.equal(await (await salsa.startRun('x', { target: 't' })).result(), 'Filed it.');
    const script = new Script(fake, refusal(404, 'not_found'));
    assert.equal((await refused((await salsa.startRun('x', { target: 't' })).result())).code, 'not_found');
    assert.equal(script.reads.length, 1);
  } finally {
    clearInterval(ticking);
  }
});

test('a run that does not end done rejects with why', async () => {
  const fake = new FakeSalsa();
  const why = 'the provider answered 401';
  new Script(fake, [{ state: 'failed', summary: why, ended_reason: 'provider' }, [['ended', why, { state: 'failed' }]]]);
  const e = await refused((await (await fake.salsa(writeAgent(scratch()))).startRun('x', { target: 't' })).result());
  assert.equal(e.message, `run_failed: ${why}`);
  assert.equal(e.data?.ended_reason, 'provider');
});

test('a timeout or an abort leaves the run going, and no read outlasts them', async () => {
  const fake = new FakeSalsa();
  const script = new Script(fake);
  const run = await (await fake.salsa(writeAgent(scratch()), { timeoutMs: 10_000 })).startRun('x', { target: 't' });
  const late = await refused(run.result({ timeoutMs: 50 }));
  assert.equal(late.code, 'timeout');
  assert.match(late.detail, /is still starting: it goes on/);
  assert.ok(script.reads.every((r) => Number(r.wait_ms) <= 50));
  await assert.rejects(run.result({ signal: AbortSignal.abort(new Error('enough')) }), /enough/);
  script.steps = [ENDS];
  assert.equal(await run.result(), 'Filed it.');
  assert.equal(script.reads.at(-1)!.wait_ms, '5000');
});

test('events come once each, and a run is found again', async () => {
  const fake = new FakeSalsa();
  const script = new Script(fake, ASKS, ENDS);
  const salsa = await fake.salsa(writeAgent(scratch()));
  const kinds: string[] = [];
  for await (const event of (await salsa.startRun('x', { target: 't' })).events()) kinds.push(event.kind);
  assert.deepEqual(kinds, ['model', 'asking', 'ended']);
  const again = await salsa.run(ID);
  assert.deepEqual([again.state, again.id], ['done', ID]);
  // Finding it reads no event; following it reads them all.
  assert.ok(Number(script.reads.at(-1)!.after) > 1e9);
  const seen: string[] = [];
  for await (const event of again.events()) seen.push(event.kind);
  assert.deepEqual(seen, kinds);
  assert.equal(await again.result(), 'Filed it.');
});
