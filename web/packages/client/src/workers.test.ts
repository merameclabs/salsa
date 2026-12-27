// Workers started ahead (workers.ts): a session takes the one that is ready, and the next is
// started when the page is idle again; one that failed to load is never handed over.

import assert from 'node:assert/strict';
import { afterEach, beforeEach, test } from 'node:test';

import { REFILL_AFTER_MS, REFILL_SETTLE_MS, keepKey, keepReady, pictureShown, sessionKey, sessionWorker } from './workers.ts';

/** Every fake worker started, in order. */
let started: FakeWorker[] = [];
/** The work waiting for the page to be idle, and for its timers (with their delays). */
let idle: (() => void)[] = [];
let timers: { work: () => void; ms: number }[] = [];

class FakeWorker {
  readonly url: string;
  readonly name: string;
  terminated = false;
  readonly listeners: (() => void)[] = [];
  constructor(url: string | URL, options: { type: string; name: string }) {
    this.url = String(url);
    this.name = options.name;
    assert.equal(options.type, 'module');
    started.push(this);
  }
  addEventListener(type: string, listener: () => void): void {
    if (type === 'error') this.listeners.push(listener);
  }
  terminate(): void {
    this.terminated = true;
  }
}

const saved = { Worker: globalThis.Worker, ric: globalThis.requestIdleCallback, setTimeout: globalThis.setTimeout, clearTimeout: globalThis.clearTimeout };
beforeEach(() => {
  started = [];
  idle = [];
  timers = [];
  Object.assign(globalThis, {
    Worker: FakeWorker,
    requestIdleCallback: (work: () => void) => idle.push(work),
    setTimeout: (work: () => void, ms: number) => {
      const timer = { work, ms };
      timers.push(timer);
      return timer;
    },
    clearTimeout: (timer: unknown) => {
      timers = timers.filter((t) => t !== timer);
    },
  });
});
afterEach(() => {
  // What a test took is replaced, and its fallback timer forgotten: the next test starts afresh.
  pictureShown();
  for (const timer of timers.splice(0)) timer.work();
  runIdle();
  Object.assign(globalThis, { Worker: saved.Worker, requestIdleCallback: saved.ric, setTimeout: saved.setTimeout, clearTimeout: saved.clearTimeout });
});

function runIdle(): void {
  for (const work of idle.splice(0)) work();
}

/** The timers run (each REFILL_AFTER_MS: no session showed a picture), then the page is idle. */
function later(): void {
  for (const timer of timers.splice(0)) {
    assert.equal(timer.ms, REFILL_AFTER_MS);
    timer.work();
  }
  runIdle();
}

/** A session's first picture has been on the screen a while: the one timer there is then is
 * the picture's (REFILL_SETTLE_MS), which runs. */
function settled(): void {
  assert.deepEqual(timers.map((timer) => timer.ms), [REFILL_SETTLE_MS], 'the picture replaces the fallback timer');
  for (const timer of timers.splice(0)) timer.work();
}

test('a page that prepared nothing starts each worker as the session asks for it', () => {
  const a = sessionWorker('/assets/net-worker.js', 'salsa-net') as unknown as FakeWorker;
  assert.deepEqual([a.url, a.name], ['/assets/net-worker.js', 'salsa-net']);
  runIdle();
  assert.equal(started.length, 1, 'and keeps none ready');
});

test('a worker kept ready is started when the page is idle, taken by the next session, and replaced', () => {
  keepReady('/a/net-worker.js', 'salsa-net');
  assert.equal(started.length, 0, 'not before the page is idle');
  runIdle();
  assert.equal(started.length, 1);
  const ready = started[0]!;
  assert.equal(sessionWorker('/a/net-worker.js', 'salsa-net'), ready);
  // The next is started a while on, once the page is idle again: not during the session's open.
  assert.equal(started.length, 1);
  runIdle();
  assert.equal(started.length, 1);
  later();
  assert.equal(started.length, 2);
  // Another name, or another URL, isn't that one.
  const other = sessionWorker('/a/net-worker.js', 'salsa-other') as unknown as FakeWorker;
  assert.notEqual(other, started[1]);
  assert.equal(sessionWorker('/a/net-worker.js', 'salsa-net'), started[1]);
  // Keeping it again keeps one, not two.
  keepReady('/a/net-worker.js', 'salsa-net');
  later();
  later();
  const kept = started.filter((w) => w.url === '/a/net-worker.js' && w.name === 'salsa-net' && !w.terminated);
  assert.equal(kept.length, 3, 'the two taken and one ready');
});

test('a worker whose script failed to load is dropped as it is taken, and the session starts its own', () => {
  keepReady('/b/display-worker.js', 'salsa-display');
  runIdle();
  const failed = started[0]!;
  for (const listener of failed.listeners) listener();
  const taken = sessionWorker('/b/display-worker.js', 'salsa-display') as unknown as FakeWorker;
  assert.notEqual(taken, failed);
  assert.equal(failed.terminated, true);
  assert.equal(taken.url, '/b/display-worker.js');
  later();
});

test('a session that takes one before the page was idle starts its own, and one is kept ready after', () => {
  keepReady('/c/codec-worker.js', 'salsa-codec-0');
  const own = sessionWorker('/c/codec-worker.js', 'salsa-codec-0') as unknown as FakeWorker;
  assert.equal(started.length, 1);
  later();
  assert.equal(started.length, 2, 'one ready, not one for each wait');
  assert.notEqual(sessionWorker('/c/codec-worker.js', 'salsa-codec-0'), own);
});

test("a session's first picture starts the next of each worker taken, once it has settled and the page is idle", () => {
  keepReady('/d/net-worker.js', 'salsa-net');
  keepReady('/d/display-worker.js', 'salsa-display');
  runIdle();
  assert.equal(started.length, 2);
  sessionWorker('/d/net-worker.js', 'salsa-net');
  sessionWorker('/d/display-worker.js', 'salsa-display');
  // During the open, nothing is started, and one fallback timer waits.
  runIdle();
  assert.equal(started.length, 2);
  assert.equal(timers.length, 1);
  pictureShown();
  // Not in the frames that put the picture on the screen, whether the page is idle or not.
  runIdle();
  assert.equal(started.length, 2, 'not before the picture has settled');
  settled();
  assert.equal(started.length, 2, 'not before the page is idle');
  runIdle();
  assert.deepEqual(started.slice(2).map((w) => w.name), ['salsa-net', 'salsa-display']);
  // A later picture, or the fallback, starts nothing more.
  pictureShown();
  later();
  assert.equal(started.length, 4);
});

/** WebCrypto's answers are tasks of their own: a moment in which a key would have been made. */
async function moment(): Promise<void> {
  await new Promise((resolve) => saved.setTimeout(resolve, 30));
}

/** The key made ahead, once WebCrypto has made and read it (it is taken). */
async function keyMade(): Promise<NonNullable<ReturnType<typeof sessionKey>>> {
  for (let tries = 0; tries < 1000; tries++) {
    const key = sessionKey();
    if (key !== null) return key;
    await new Promise((resolve) => saved.setTimeout(resolve, 5));
  }
  throw new Error('no key was made ahead');
}

test('a key pair made ahead is one session\'s, with its public half read, and the next is made after a first picture', async () => {
  // None before the page keeps one, and none before it is idle.
  assert.equal(sessionKey(), null);
  keepKey();
  await moment();
  assert.equal(sessionKey(), null);
  runIdle();
  const first = await keyMade();
  assert.equal(first.keys.privateKey.extractable, false);
  assert.deepEqual(Object.keys(first.jwk).sort(), ['crv', 'kty', 'x', 'y']);
  // Taken: the next session's is another key, made once this one has shown its picture (or the
  // time is up), when the page is idle; not during the open.
  assert.equal(sessionKey(), null);
  await moment();
  assert.equal(sessionKey(), null);
  pictureShown();
  runIdle();
  await moment();
  assert.equal(sessionKey(), null, 'not before the picture has settled');
  settled();
  await moment();
  assert.equal(sessionKey(), null, 'not before the page is idle');
  runIdle();
  const second = await keyMade();
  assert.notEqual(second.jwk.x, first.jwk.x);
  later();
  assert.ok((await keyMade()) !== null, 'with no picture, after REFILL_AFTER_MS');
});
