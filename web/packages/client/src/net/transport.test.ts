// The transport choice, with the transports and the clock injected: the
// race, `?transport=`, when WebTransport can be tried, the reliability check, and a stream's
// frames.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ByteWriter, type Frame, encodeFrame } from '../swp/index.ts';
import {
  type DatagramsLike,
  type Dialers,
  type Dialing,
  type Transport,
  type WebTransportConstructor,
  type WebTransportLike,
  EARLY_FRAMES,
  FALLBACK_DELAY_MS,
  StreamFrames,
  WSS_RACE_DELAY_MS,
  alone,
  askEarlyChallenge,
  connect,
  dialWebTransport,
  isWebKit,
  transportMode,
  withFallback,
} from './transport.ts';

const HASH = 'ab'.repeat(32);

/** A transport that records what is sent on it and how it is closed. */
function fakeTransport(name: 'wss' | 'webtransport') {
  const sent: Uint8Array[] = [];
  const closes: [number | undefined, string | undefined][] = [];
  const transport: Transport = {
    name,
    onframes: null,
    ondatagram: null,
    onfault: null,
    onerror: null,
    onclose: null,
    send: (bytes) => void sent.push(bytes),
    sendDatagram: () => false,
    close: (code, reason) => void closes.push([code, reason]),
  };
  return { transport, sent, closes };
}

/** A dial the test resolves or rejects, which records whether it was given up. */
function fakeDial(name: 'wss' | 'webtransport') {
  const link = fakeTransport(name);
  let resolve!: (t: Transport) => void;
  let reject!: (e: Error) => void;
  const ready = new Promise<Transport>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  ready.catch(() => {});
  const dial = {
    ...link,
    aborted: false,
    connect: () => resolve(link.transport),
    fail: () => reject(new Error(`${name} can't connect`)),
    dialing: { ready, abort: () => void (dial.aborted = true) } satisfies Dialing,
  };
  return dial;
}

/** Dialers that hand out fake dials, and a clock the test moves. */
function harness(options: { api?: boolean } = {}) {
  const webtransport: (ReturnType<typeof fakeDial> & { hashes: string[] })[] = [];
  const wss: ReturnType<typeof fakeDial>[] = [];
  const timers: { run: () => void; ms: number; cleared: boolean; fired: boolean }[] = [];
  const dialers: Dialers = {
    webtransport:
      options.api === false
        ? null
        : (hashes) => {
            const dial = { ...fakeDial('webtransport'), hashes };
            // `aborted` is read through the object the dialing closes over.
            dial.dialing = { ready: dial.dialing.ready, abort: () => void (dial.aborted = true) };
            webtransport.push(dial);
            return dial.dialing;
          },
    wss: () => {
      const dial = fakeDial('wss');
      dial.dialing = { ready: dial.dialing.ready, abort: () => void (dial.aborted = true) };
      wss.push(dial);
      return dial.dialing;
    },
    setTimeout: (run, ms) => {
      const timer = { run, ms, cleared: false, fired: false };
      timers.push(timer);
      return timer;
    },
    clearTimeout: (timer) => {
      if (timer !== undefined) (timer as { cleared: boolean }).cleared = true;
    },
  };
  /** Fires the timers that are due, as the clock would. */
  const elapse = () => {
    for (const timer of timers) {
      if (!timer.cleared && !timer.fired) {
        timer.fired = true;
        timer.run();
      }
    }
  };
  return { dialers, webtransport, wss, timers, elapse };
}

/** Lets promise reactions run. */
const settle = () => new Promise<void>((resolve) => setImmediate(resolve));

/** Whether `promise` has settled, and how. */
async function outcome(promise: Promise<Transport>): Promise<'pending' | 'rejected' | Transport> {
  const pending = Symbol('pending');
  try {
    const first = await Promise.race([promise, settle().then(() => pending)]);
    return first === pending ? 'pending' : (first as Transport);
  } catch {
    return 'rejected';
  }
}

test('the race prefers WebTransport and never opens WSS when it is ready in time', async () => {
  const h = harness();
  const race = connect('auto', [HASH], h.dialers);
  // WebTransport starts first, pinned to the ticket response's hashes; WSS waits for the clock.
  assert.equal(h.webtransport.length, 1);
  assert.deepEqual(h.webtransport[0]?.hashes, [HASH]);
  assert.equal(h.wss.length, 0);
  assert.deepEqual(
    h.timers.map((t) => t.ms),
    [WSS_RACE_DELAY_MS],
  );
  assert.equal(await outcome(race.ready), 'pending');
  h.webtransport[0]?.connect();
  assert.equal(await race.ready, h.webtransport[0]?.transport);
  // The timer is gone, and no WebSocket was ever made.
  assert.equal(h.timers[0]?.cleared, true);
  h.elapse();
  await settle();
  assert.equal(h.wss.length, 0);
  assert.equal(h.webtransport[0]?.aborted, false);
});

test('WSS starts 250 ms after WebTransport, and the first to be ready wins', async () => {
  assert.equal(WSS_RACE_DELAY_MS, 250);
  // WSS is ready first.
  let h = harness();
  let race = connect('auto', [HASH], h.dialers);
  await settle();
  assert.equal(h.wss.length, 0, 'not before the 250 ms');
  h.elapse();
  assert.equal(h.wss.length, 1, 'at the 250 ms');
  assert.equal(await outcome(race.ready), 'pending');
  h.wss[0]?.connect();
  assert.equal(await race.ready, h.wss[0]?.transport);
  assert.equal(h.webtransport[0]?.aborted, true);

  // WebTransport is ready first, after WSS has started.
  h = harness();
  race = connect('auto', [HASH], h.dialers);
  h.elapse();
  assert.equal(h.wss.length, 1);
  h.webtransport[0]?.connect();
  assert.equal(await race.ready, h.webtransport[0]?.transport);
  assert.equal(h.wss[0]?.aborted, true);
  assert.equal(h.webtransport[0]?.aborted, false);
  // Each connection races again: nothing is remembered.
  const again = connect('auto', [HASH], h.dialers);
  assert.equal(h.webtransport.length, 2);
  again.cancel();
  assert.equal(h.webtransport[1]?.aborted, true);
});

test('a WebTransport that fails before 250 ms starts WSS at once', async () => {
  const h = harness();
  const race = connect('auto', [HASH], h.dialers);
  assert.equal(h.wss.length, 0);
  h.webtransport[0]?.fail();
  await settle();
  // Without the clock moving.
  assert.equal(h.wss.length, 1);
  assert.equal(h.timers[0]?.cleared, true);
  assert.equal(await outcome(race.ready), 'pending');
  h.wss[0]?.connect();
  assert.equal(await race.ready, h.wss[0]?.transport);
  h.elapse();
  assert.equal(h.wss.length, 1, 'one WebSocket, not two');

  // If both fail, the connection failed: in either order.
  const both = harness();
  const failed = connect('auto', [HASH], both.dialers);
  both.webtransport[0]?.fail();
  await settle();
  both.wss[0]?.fail();
  assert.equal(await outcome(failed.ready), 'rejected');
  const late = harness();
  const lost = connect('auto', [HASH], late.dialers);
  late.elapse();
  late.wss[0]?.fail();
  await settle();
  assert.equal(await outcome(lost.ready), 'pending', 'WebTransport may still connect');
  late.webtransport[0]?.fail();
  assert.equal(await outcome(lost.ready), 'rejected');
});

test('the loser of the race is closed without a frame', async () => {
  // WebTransport wins: the WebSocket that had started is closed, having sent nothing.
  let h = harness();
  let race = connect('auto', [HASH], h.dialers);
  h.elapse();
  h.webtransport[0]?.connect();
  await race.ready;
  assert.equal(h.wss[0]?.aborted, true);
  assert.deepEqual(h.wss[0]?.sent, []);
  // The race itself sends nothing on the winner either: Hello is the connection's to send.
  assert.deepEqual(h.webtransport[0]?.sent, []);
  // A loser that becomes ready afterwards stays closed, and is never handed over.
  h.wss[0]?.connect();
  await settle();
  assert.equal(await race.ready, h.webtransport[0]?.transport);
  assert.deepEqual(h.wss[0]?.sent, []);

  // WSS wins: the WebTransport is closed, having sent nothing, and stays so if it gets ready.
  h = harness();
  race = connect('auto', [HASH], h.dialers);
  h.elapse();
  h.wss[0]?.connect();
  await race.ready;
  assert.equal(h.webtransport[0]?.aborted, true);
  h.webtransport[0]?.connect();
  await settle();
  assert.equal(await race.ready, h.wss[0]?.transport);
  assert.deepEqual(h.webtransport[0]?.sent, []);
  assert.deepEqual(h.wss[0]?.sent, []);
});

test('?transport=wss never opens a WebTransport, and ?transport=webtransport never falls back', async () => {
  assert.equal(transportMode('wss'), 'wss');
  assert.equal(transportMode('webtransport'), 'webtransport');
  for (const other of [null, '', 'auto', 'WSS', 'quic']) assert.equal(transportMode(other), 'auto');

  let h = harness();
  const wss = connect('wss', [HASH], h.dialers);
  assert.equal(h.webtransport.length, 0);
  assert.equal(h.timers.length, 0);
  assert.equal(h.wss.length, 1);
  h.wss[0]?.connect();
  assert.equal(await wss.ready, h.wss[0]?.transport);

  h = harness();
  const only = connect('webtransport', [HASH], h.dialers);
  assert.equal(h.webtransport.length, 1);
  assert.equal(h.timers.length, 0, 'no race, so no clock');
  h.elapse();
  h.webtransport[0]?.fail();
  assert.equal(await outcome(only.ready), 'rejected');
  assert.equal(h.wss.length, 0, 'nothing falls back');
  // Where WebTransport can't be tried at all, it fails too.
  h = harness();
  assert.equal(await outcome(connect('webtransport', [], h.dialers).ready), 'rejected');
  h = harness({ api: false });
  assert.equal(await outcome(connect('webtransport', [HASH], h.dialers).ready), 'rejected');
  assert.equal(h.wss.length, 0);
});

test('in WebKit auto is WSS alone, and ?transport=webtransport still tries WebTransport', async () => {
  // Safari 27.2 on macOS 15.8: a WebTransport that sends nothing, and a networking process that
  // crashed under it.
  let h = harness();
  h.dialers.autoWebTransport = false;
  const race = connect('auto', [HASH], h.dialers);
  assert.equal(h.webtransport.length, 0);
  assert.equal(h.timers.length, 0, 'no race, so no clock');
  assert.equal(h.wss.length, 1);
  h.wss[0]?.connect();
  assert.equal(await race.ready, h.wss[0]?.transport);
  h = harness();
  h.dialers.autoWebTransport = false;
  connect('webtransport', [HASH], h.dialers);
  assert.equal(h.webtransport.length, 1);
  assert.equal(h.wss.length, 0);
});

test('a user agent is WebKit\'s for Safari and any browser on iOS, not for Chromium\'s or Firefox', () => {
  const webkit = [
    // Safari 27.2 on macOS 15.8.3, and Safari on an iPad.
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/27.2 Safari/605.1.15',
    'Mozilla/5.0 (iPad; CPU OS 26_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.1 Mobile/15E148 Safari/604.1',
    // Chrome on iOS is WebKit underneath.
    'Mozilla/5.0 (iPhone; CPU iPhone OS 26_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/158.0.0.0 Mobile/15E148 Safari/604.1',
  ];
  const other = [
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36',
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36 Edg/157.0.0.0',
    'Mozilla/5.0 (X11; Linux aarch64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/158.0.0.0 Safari/537.36',
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:161.0) Gecko/20100101 Firefox/161.0',
    '',
  ];
  for (const ua of webkit) assert.equal(isWebKit(ua), true, ua);
  for (const ua of other) assert.equal(isWebKit(ua), false, ua);
});

test('without certificate hashes or the WebTransport API the page uses WSS', async () => {
  // No hash in the ticket response (`--webtransport off`): WSS at once, with no 250 ms.
  let h = harness();
  let race = connect('auto', [], h.dialers);
  assert.equal(h.webtransport.length, 0);
  assert.equal(h.wss.length, 1);
  assert.equal(h.timers.length, 0);
  h.wss[0]?.connect();
  assert.equal((await race.ready).name, 'wss');
  // No `WebTransport` constructor in the worker: the same.
  h = harness({ api: false });
  race = connect('auto', [HASH], h.dialers);
  assert.equal(h.wss.length, 1);
  assert.equal(h.timers.length, 0);
  h.wss[0]?.connect();
  assert.equal((await race.ready).name, 'wss');
});

/** How a stand-in session's datagrams look: Chromium's `writable`, or Safari's `createWritable()`
 * alone, and the session's `maxDatagramSize`. */
interface FakeDatagrams {
  createWritable?: boolean;
  maxDatagramSize?: number;
}

/** A stand-in for `WebTransport`: its streams and datagrams are the test's. */
function fakeSession(reliability?: string, shape: FakeDatagrams = {}) {
  const made: { url: string; options: ConstructorParameters<WebTransportConstructor>[1] }[] = [];
  const sessions: FakeSession[] = [];
  class FakeSession implements WebTransportLike {
    readonly ready = Promise.resolve();
    readonly closed = new Promise<{ closeCode?: number; reason?: string }>(() => {});
    closes: unknown[] = [];
    main!: ReadableStreamDefaultController<Uint8Array>;
    streams!: ReadableStreamDefaultController<ReadableStream<Uint8Array>>;
    readonly incomingUnidirectionalStreams = new ReadableStream<ReadableStream<Uint8Array>>({
      start: (controller) => void (this.streams = controller),
    });
    written: Uint8Array[] = [];
    /** The datagrams the page sent, and how many writers it made, of which kind. */
    sentDatagrams: Uint8Array[] = [];
    writers: string[] = [];
    incoming!: ReadableStreamDefaultController<Uint8Array>;
    readonly datagrams: DatagramsLike;
    constructor(url: string, options: ConstructorParameters<WebTransportConstructor>[1]) {
      const writable = (kind: string) => {
        this.writers.push(kind);
        return new WritableStream<Uint8Array>({ write: (chunk) => void this.sentDatagrams.push(chunk) });
      };
      const readable = new ReadableStream<Uint8Array>({ start: (c) => void (this.incoming = c) });
      const datagrams: { -readonly [K in keyof DatagramsLike]: DatagramsLike[K] } = { readable };
      if (shape.createWritable === true) datagrams.createWritable = () => writable('createWritable');
      else Object.defineProperty(datagrams, 'writable', { get: () => writable('writable') });
      if (shape.maxDatagramSize !== undefined) datagrams.maxDatagramSize = shape.maxDatagramSize;
      this.datagrams = datagrams;
      made.push({ url, options });
      if (reliability !== undefined) (this as { reliability?: string }).reliability = reliability;
      sessions.push(this);
    }
    createBidirectionalStream() {
      const readable = new ReadableStream<Uint8Array>({ start: (controller) => void (this.main = controller) });
      const writable = new WritableStream<Uint8Array>({ write: (chunk) => void this.written.push(chunk) });
      return Promise.resolve({ readable, writable });
    }
    close(info?: unknown) {
      this.closes.push(info);
    }
  }
  return { ctor: FakeSession as unknown as WebTransportConstructor, made, sessions };
}

test("a WebTransport whose reliability isn't supports-unreliable counts as failed", async () => {
  // HTTP/2 (Safari's silent fallback, which the edge doesn't serve): closed, and failed.
  const h2 = fakeSession('reliable-only');
  const failed = dialWebTransport(h2.ctor, 'https://127.0.0.1:8443/swp', [HASH]);
  assert.equal(await outcome(failed.ready), 'rejected');
  assert.equal(h2.sessions[0]?.closes.length, 1);
  // HTTP/3 says so, or (Chromium 156) has no such attribute: both pass.
  for (const reliability of ['supports-unreliable', undefined]) {
    const h3 = fakeSession(reliability);
    const dialing = dialWebTransport(h3.ctor, 'https://127.0.0.1:8443/swp?dev_latency_ms=5', [HASH]);
    const transport = await dialing.ready;
    assert.equal(transport.name, 'webtransport');
    assert.equal(h3.sessions[0]?.closes.length, 0);
    // What the session was asked for: HTTP/3 only, no pooling, and the pinned hash.
    assert.equal(h3.made[0]?.url, 'https://127.0.0.1:8443/swp?dev_latency_ms=5');
    const options = h3.made[0]?.options;
    assert.equal(options?.requireUnreliable, true);
    assert.equal(options?.allowPooling, false);
    assert.equal(options?.serverCertificateHashes.length, 1);
    assert.equal(options?.serverCertificateHashes[0]?.algorithm, 'sha-256');
    assert.deepEqual(options?.serverCertificateHashes[0]?.value, new Uint8Array(32).fill(0xab));
    // Giving it up closes the session.
    dialing.abort();
    assert.equal(h3.sessions[0]?.closes.length, 1);
  }
});

function wire(frames: Frame[]): Uint8Array {
  const out = new ByteWriter();
  for (const frame of frames) encodeFrame(frame, out);
  return out.finish();
}

test('frames split across stream chunks reassemble, and a stream that ends inside a frame is an error', async () => {
  const frames: Frame[] = [
    { channel: 0, flags: 0, payload: new Uint8Array([1, 2, 3]) },
    { channel: 3, flags: 1, payload: new Uint8Array(300).fill(7) },
    { channel: 3, flags: 0, payload: new Uint8Array(0) },
    { channel: 4, flags: 0, payload: new Uint8Array(65_536).fill(9) },
  ];
  const bytes = wire(frames);
  for (const piece of [1, 2, 7, 4096, bytes.length]) {
    const stream = new StreamFrames();
    const got: Frame[] = [];
    for (let at = 0; at < bytes.length; at += piece) got.push(...stream.push(bytes.subarray(at, at + piece)));
    assert.deepEqual(got, frames, `pieces of ${piece}`);
    assert.equal(stream.empty, true);
  }
  // A frame's own fault isn't waited out.
  assert.throws(() => new StreamFrames().push(new Uint8Array([0, 0x80, 0])), { code: 'reserved_flags' });

  // Through a session: the main stream's frames in order, a unidirectional stream's marked bulk,
  // and an end inside a frame is a fault.
  const fake = fakeSession();
  const transport = await dialWebTransport(fake.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  const session = fake.sessions[0];
  assert.ok(session !== undefined);
  const heard: [number, boolean][] = [];
  const faults: string[] = [];
  transport.onframes = (got, bulk) => void heard.push(...got.map((f): [number, boolean] => [f.channel, bulk]));
  transport.onfault = (detail) => void faults.push(detail);
  session.main.enqueue(bytes.subarray(0, 2));
  await settle();
  assert.deepEqual(heard, []);
  session.main.enqueue(bytes.subarray(2));
  await settle();
  assert.deepEqual(heard, [
    [0, false],
    [3, false],
    [3, false],
    [4, false],
  ]);
  let video!: ReadableStreamDefaultController<Uint8Array>;
  session.streams.enqueue(new ReadableStream<Uint8Array>({ start: (c) => void (video = c) }));
  const frame17 = wire([{ channel: 17, flags: 0, payload: new Uint8Array([5]) }]);
  video.enqueue(frame17.subarray(0, 1));
  video.enqueue(frame17.subarray(1));
  await settle();
  assert.deepEqual(heard.slice(4), [[17, true]]);
  assert.deepEqual(faults, []);
  // What the client refuses: another channel on that stream, a second stream for a channel, a
  // channel below 16 on a unidirectional stream, and a channel from 16 up on the main stream.
  video.enqueue(wire([{ channel: 16, flags: 0, payload: new Uint8Array(1) }]));
  await settle();
  assert.deepEqual(faults, ['frames of channels 17 and 16 on one stream']);
  const frame16 = wire([{ channel: 16, flags: 0, payload: new Uint8Array([5]) }]);
  session.streams.enqueue(new ReadableStream<Uint8Array>({ start: (c) => c.enqueue(frame16) }));
  session.streams.enqueue(new ReadableStream<Uint8Array>({ start: (c) => c.enqueue(frame16) }));
  await settle();
  assert.equal(faults[1], 'a second stream for channel 16');
  session.streams.enqueue(
    new ReadableStream<Uint8Array>({
      start: (c) => c.enqueue(wire([{ channel: 4, flags: 0, payload: new Uint8Array(1) }])),
    }),
  );
  await settle();
  assert.equal(faults[2], 'a frame of channel 4 on a unidirectional stream');
  session.main.enqueue(wire([{ channel: 16, flags: 0, payload: new Uint8Array(1) }]));
  await settle();
  assert.equal(faults[3], 'a frame of channel 16 on the main stream');

  // A stream that ends inside a frame.
  const cut = fakeSession();
  const ended = await dialWebTransport(cut.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  const cutFaults: string[] = [];
  ended.onfault = (detail) => void cutFaults.push(detail);
  cut.sessions[0]?.main.enqueue(bytes.subarray(0, 5));
  cut.sessions[0]?.main.close();
  await settle();
  assert.deepEqual(cutFaults, ['a stream ended inside a frame']);
  // Sending writes the main stream, in order.
  ended.send(new Uint8Array([1]));
  ended.send(new Uint8Array([2, 3]));
  await settle();
  assert.deepEqual(cut.sessions[0]?.written, [new Uint8Array([1]), new Uint8Array([2, 3])]);
});

test("the edge's early Challenge: asked for in the URL, taken from a stream of its own, and kept until the connection listens", async () => {
  // The page's dialers ask for it, beside whatever the ticket's URL asks.
  assert.equal(askEarlyChallenge('wss://salsa.example/swp'), 'wss://salsa.example/swp?challenge=early');
  assert.equal(askEarlyChallenge('wss://salsa.example/swp?dev_latency_ms=40'), 'wss://salsa.example/swp?dev_latency_ms=40&challenge=early');
  assert.equal(askEarlyChallenge('wss://salsa.example/swp?challenge=early'), 'wss://salsa.example/swp?challenge=early');
  assert.equal(askEarlyChallenge('not a url'), 'not a url');

  // Over WebTransport it comes on a unidirectional stream: one frame of channel 0. It arrives
  // before the connection has taken the transport (one dialed ahead of its ticket), and is handed
  // over as the connection sets `onframes`, as the main stream's, before what follows.
  const fake = fakeSession();
  const transport = await dialWebTransport(fake.ctor, 'https://127.0.0.1:8443/swp?challenge=early', [HASH]).ready;
  const session = fake.sessions[0];
  assert.ok(session !== undefined);
  const challenge = wire([{ channel: 0, flags: 0, payload: new Uint8Array([14, 1, 2]) }]);
  session.streams.enqueue(new ReadableStream<Uint8Array>({ start: (c) => (c.enqueue(challenge), c.close()) }));
  await settle();
  const heard: [number, boolean, number][] = [];
  const faults: string[] = [];
  transport.onfault = (detail) => void faults.push(detail);
  transport.onframes = (got, bulk) => void heard.push(...got.map((f): [number, boolean, number] => [f.channel, bulk, f.payload[0]!]));
  assert.deepEqual(heard, [[0, false, 14]], 'kept, then handed over in order, not as bulk');
  session.main.enqueue(wire([{ channel: 0, flags: 0, payload: new Uint8Array([2]) }]));
  await settle();
  assert.deepEqual(heard.slice(1), [[0, false, 2]]);
  assert.deepEqual(faults, []);
  // One such stream, of one whole frame: a second is refused, as any channel below 16 there.
  session.streams.enqueue(new ReadableStream<Uint8Array>({ start: (c) => c.enqueue(challenge) }));
  await settle();
  assert.deepEqual(faults, ['a frame of channel 0 on a unidirectional stream']);

  // A message cut in frames isn't the early Challenge.
  const cut = fakeSession();
  const other = await dialWebTransport(cut.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  const cutFaults: string[] = [];
  other.onfault = (detail) => void cutFaults.push(detail);
  cut.sessions[0]?.streams.enqueue(
    new ReadableStream<Uint8Array>({ start: (c) => c.enqueue(wire([{ channel: 0, flags: 1, payload: new Uint8Array([14]) }])) }),
  );
  await settle();
  assert.deepEqual(cutFaults, ['a frame of channel 0 on a unidirectional stream']);

  // An edge sends nothing else before Hello: more than a few frames kept is a fault.
  const flood = fakeSession();
  const flooded = await dialWebTransport(flood.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  const floodFaults: string[] = [];
  flooded.onfault = (detail) => void floodFaults.push(detail);
  for (let i = 0; i <= EARLY_FRAMES; i++) {
    flood.sessions[0]?.main.enqueue(wire([{ channel: 0, flags: 0, payload: new Uint8Array([9]) }]));
    await settle();
  }
  assert.deepEqual(floodFaults, ['frames before Hello']);
});

test('datagrams use createWritable where it exists, else writable', async () => {
  // Chromium: `writable`, read once for the session.
  const chromium = fakeSession(undefined, {});
  const a = await dialWebTransport(chromium.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  assert.equal(a.sendDatagram(new Uint8Array([1, 0, 1, 9])), true);
  assert.equal(a.sendDatagram(new Uint8Array([1, 0, 1, 8])), true);
  await settle();
  assert.deepEqual(chromium.sessions[0]?.writers, ['writable']);
  assert.deepEqual(chromium.sessions[0]?.sentDatagrams, [new Uint8Array([1, 0, 1, 9]), new Uint8Array([1, 0, 1, 8])]);
  // Nothing went on the main stream.
  assert.deepEqual(chromium.sessions[0]?.written, []);
  // Safari 26.4: `createWritable()`, called once.
  const safari = fakeSession(undefined, { createWritable: true });
  const b = await dialWebTransport(safari.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  assert.equal(b.sendDatagram(new Uint8Array([1, 0, 0])), true);
  assert.equal(b.sendDatagram(new Uint8Array([1, 0, 0])), true);
  await settle();
  assert.deepEqual(safari.sessions[0]?.writers, ['createWritable']);
  assert.equal(safari.sessions[0]?.sentDatagrams.length, 2);

  // The server's datagrams: channel 7's frames reach the connection; anything else faults.
  const heard: Frame[] = [];
  const faults: string[] = [];
  a.ondatagram = (frame) => void heard.push(frame);
  a.onfault = (detail) => void faults.push(detail);
  const session = chromium.sessions[0]!;
  session.incoming.enqueue(wire([{ channel: 7, flags: 0, payload: new Uint8Array([1, 2]) }]));
  await settle();
  assert.deepEqual(heard, [{ channel: 7, flags: 0, payload: new Uint8Array([1, 2]) }]);
  session.incoming.enqueue(wire([{ channel: 16, flags: 0, payload: new Uint8Array([1]) }]));
  await settle();
  assert.deepEqual(faults, ['bad datagram: channel 16']);
  for (const [bytes, why] of [
    [wire([{ channel: 7, flags: 1, payload: new Uint8Array([1]) }]), 'bad datagram: a frame with MORE set'],
    [Uint8Array.of(...wire([{ channel: 7, flags: 0, payload: new Uint8Array([1]) }]), 0), 'bad datagram: bytes after the frame'],
    [wire([{ channel: 7, flags: 0, payload: new Uint8Array(997) }]), 'bad datagram: 1001 bytes is over 1000'],
  ] as const) {
    const fresh = fakeSession();
    const link = await dialWebTransport(fresh.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
    const seen: string[] = [];
    link.onfault = (detail) => void seen.push(detail);
    fresh.sessions[0]!.incoming.enqueue(bytes);
    await settle();
    assert.deepEqual(seen, [why]);
  }
});

test("a datagram over 1000 bytes or the session's limit is not sent", async () => {
  const at = (n: number) => new Uint8Array(n);
  // No `maxDatagramSize`: the limit is 1,000.
  const plain = fakeSession();
  const a = await dialWebTransport(plain.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  assert.equal(a.sendDatagram(at(1000)), true);
  assert.equal(a.sendDatagram(at(1001)), false);
  // A session that takes more is still held to 1,000.
  const big = fakeSession(undefined, { maxDatagramSize: 1200 });
  const b = await dialWebTransport(big.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  assert.equal(b.sendDatagram(at(1000)), true);
  assert.equal(b.sendDatagram(at(1001)), false);
  // A session that takes less holds the page to its limit.
  const small = fakeSession(undefined, { maxDatagramSize: 600 });
  const c = await dialWebTransport(small.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  assert.equal(c.sendDatagram(at(600)), true);
  assert.equal(c.sendDatagram(at(601)), false);
  await settle();
  assert.deepEqual(
    [plain, big, small].map((f) => f.sessions[0]!.sentDatagrams.map((d) => d.length)),
    [[1000], [1000], [600]],
  );
  // What wasn't sent went nowhere: the caller puts it on the main stream.
  assert.deepEqual(small.sessions[0]!.written, []);
});

test("channel 17's frame streams: each stream's messages whole, and a reset one's part dropped", async () => {
  const fake = fakeSession();
  const transport = await dialWebTransport(fake.ctor, 'https://127.0.0.1:8443/swp', [HASH]).ready;
  const session = fake.sessions[0];
  assert.ok(session !== undefined);
  const heard: Frame[][] = [];
  const faults: string[] = [];
  transport.onframes = (got, bulk) => {
    assert.equal(bulk, true);
    heard.push(got);
  };
  transport.onfault = (detail) => void faults.push(detail);
  const part = (flags: number, byte: number): Frame => ({ channel: 17, flags, payload: new Uint8Array([byte]) });
  const streams: ReadableStreamDefaultController<Uint8Array>[] = [];
  for (let i = 0; i < 3; i++) {
    session.streams.enqueue(new ReadableStream<Uint8Array>({ start: (c) => void streams.push(c) }));
  }
  await settle();
  const [main, frames, reset] = streams;
  assert.ok(main !== undefined && frames !== undefined && reset !== undefined);
  // Channel 17's own stream and a frame stream, their messages' frames interleaved on the wire:
  // each message comes whole, so the channel's reassembly never mixes the two.
  main.enqueue(wire([part(1, 1)]));
  frames.enqueue(wire([part(1, 2)]));
  reset.enqueue(wire([part(1, 3)]));
  await settle();
  assert.equal(heard.length, 0);
  main.enqueue(wire([part(0, 1), part(1, 4)]));
  await settle();
  frames.enqueue(wire([part(0, 2)]));
  await settle();
  assert.deepEqual(
    heard.map((got) => got.map((f) => f.payload[0])),
    [[1, 1], [2, 2]],
  );
  // The server resets the third mid-message: what it held is dropped, and isn't a fault.
  reset.error(new Error('reset'));
  await settle();
  main.enqueue(wire([part(0, 4)]));
  await settle();
  assert.deepEqual(
    heard.map((got) => got.map((f) => f.payload[0])),
    [[1, 1], [2, 2], [4, 4]],
  );
  assert.deepEqual(faults, []);
  // A frame stream that ends inside a message is a fault, as one that ends inside a frame.
  frames.enqueue(wire([part(1, 5)]));
  frames.close();
  await settle();
  assert.deepEqual(faults, ['a stream ended inside a frame']);
});

/** A race to the session's node's own URL (`node`'s dials), and the instance's
 * over WSS (`instance`'s) once it fails or at `FALLBACK_DELAY_MS`. */
function direct() {
  const node = harness();
  const instance = harness();
  const race = withFallback(connect('auto', [HASH], node.dialers), () => alone(instance.dialers.wss()), node.dialers);
  /** Fires the fallback's timer alone, not the WebTransport race's. */
  const deadline = () => {
    for (const timer of node.timers) {
      if (timer.ms === FALLBACK_DELAY_MS && !timer.cleared && !timer.fired) {
        timer.fired = true;
        timer.run();
      }
    }
  };
  return { node, instance, race, deadline };
}

test("a node's own URL that answers carries the connection, and the instance's is never dialed", async () => {
  const { node, instance, race, deadline } = direct();
  node.webtransport[0]!.connect();
  assert.equal(await outcome(race.ready), node.webtransport[0]!.transport);
  assert.equal(race.fellBack, false);
  deadline();
  assert.equal(instance.wss.length, 0);
});

test("a node's own URL that fails, as a wrong name does, falls back to the instance's at once", async () => {
  const { node, instance, race } = direct();
  node.webtransport[0]!.fail();
  await settle();
  node.wss[0]!.fail();
  await settle();
  // Before the fallback's deadline.
  assert.equal(instance.wss.length, 1);
  assert.equal(await outcome(race.ready), 'pending');
  instance.wss[0]!.connect();
  assert.equal(await outcome(race.ready), instance.wss[0]!.transport);
  assert.equal(race.fellBack, true);
  assert.deepEqual(instance.wss[0]!.sent, []);
});

test("a node's own URL that is silent has the instance's dialed beside it at the deadline, and the first ready wins", async () => {
  // The fallback first: the node's dials are given up, having sent nothing.
  const a = direct();
  a.node.elapse();
  await settle();
  assert.equal(a.instance.wss.length, 1);
  a.instance.wss[0]!.connect();
  assert.equal(await outcome(a.race.ready), a.instance.wss[0]!.transport);
  assert.equal(a.race.fellBack, true);
  assert.ok(a.node.webtransport[0]!.aborted && a.node.wss[0]!.aborted);
  // The node's first: the fallback is given up.
  const b = direct();
  b.deadline();
  assert.equal(b.instance.wss.length, 1);
  b.node.webtransport[0]!.connect();
  assert.equal(await outcome(b.race.ready), b.node.webtransport[0]!.transport);
  assert.equal(b.race.fellBack, false);
  assert.ok(b.instance.wss[0]!.aborted);
  // Both fail: the connection fails.
  const c = direct();
  c.deadline();
  c.instance.wss[0]!.fail();
  await settle();
  assert.equal(await outcome(c.race.ready), 'pending');
  c.node.webtransport[0]!.fail();
  await settle();
  c.node.wss[0]!.fail();
  assert.equal(await outcome(c.race.ready), 'rejected');
  // Given up: everything dialed is closed.
  const d = direct();
  d.deadline();
  d.race.cancel();
  assert.ok(d.node.webtransport[0]!.aborted && d.instance.wss[0]!.aborted);
});
