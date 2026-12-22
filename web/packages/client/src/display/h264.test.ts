// Passthrough's H.264 (h264.ts, through passthrough.ts), with a fake
// `VideoDecoder` and a fake compositor, and the WASM codecs that 00.web.build makes.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { initSync } from './codecs/salsa_codecs.js';
import { type DecoderApi, H264_TIMEOUT_MS } from './h264.ts';
import { DisplayError } from './model.ts';
import { type Gl, type Hooks, Passthrough } from './passthrough.ts';
import type { Pool } from './pool.ts';
import { COLOR_SPACE } from './video.ts';
import type { DisplayMessage } from '../swp/display.ts';

initSync({
  module: new WebAssembly.Module(readFileSync(new URL('./codecs/salsa_codecs_bg.wasm', import.meta.url))),
});

const hex = (s: string): Uint8Array => Uint8Array.from(s.match(/../g)!.map((b) => parseInt(b, 16)));
/** F3's SPS (1024 × 768, avc1.42c01f), the same at level 4.0 (avc1.42c028), and its PPS. Slices
 * are only their NAL type here: the fake decoder reads nothing. */
const SPS = hex('6742c01f8c68040061a01e1108d4');
const SPS_L40 = hex('6742c0288c68040061a01e1108d4');
const PPS = hex('68ce3c80');
const IDR = hex('65888421');
const P = hex('419a0204');
const au = (...nals: Uint8Array[]): Uint8Array => Uint8Array.from(nals.flatMap((n) => [0, 0, 0, 1, ...n]));
const KEY = au(SPS, PPS, IDR);
const DELTA = au(P);

type R = [number, number, number, number];

function stream(rects: R[], unit: Uint8Array): Uint8Array {
  const out = new Uint8Array(4 + rects.length * 10 + unit.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, rects.length, true);
  rects.forEach((r, i) => r.forEach((v, j) => view.setUint16(4 + i * 8 + j * 2, v, true)));
  out.set(unit, 4 + rects.length * 10);
  return out;
}

/** An AVC444 payload at LC 0: the main view, then the auxiliary one. */
function lc0(main: Uint8Array, aux: Uint8Array): Uint8Array {
  const out = new Uint8Array(4 + main.length + aux.length);
  new DataView(out.buffer).setUint32(0, main.length, true);
  out.set(main, 4);
  out.set(aux, 4 + main.length);
  return out;
}

class FakeFrame {
  closed = false;
  readonly timestamp: number;
  constructor(timestamp: number) {
    this.timestamp = timestamp;
  }
  close(): void {
    this.closed = true;
  }
}

interface Chunk {
  type: 'key' | 'delta';
  timestamp: number;
  data: Uint8Array;
}

class FakeDecoder {
  state = 'unconfigured';
  configs: VideoDecoderConfig[] = [];
  chunks: Chunk[] = [];
  readonly init: { output: (f: FakeFrame) => void; error: (e: DOMException) => void };
  readonly api: FakeApi;
  constructor(init: FakeDecoder['init'], api: FakeApi) {
    this.init = init;
    this.api = api;
  }
  configure(c: VideoDecoderConfig): void {
    this.configs.push(c);
    this.state = 'configured';
  }
  decode(chunk: Chunk): void {
    this.chunks.push(chunk);
    if (!this.api.outputs) return;
    // A decoder that holds `hold` frames gives a chunk's picture out only once that many more
    // have come in.
    const due = this.chunks.at(-1 - this.api.hold);
    if (due === undefined) return;
    const out = () => this.output(due.timestamp);
    if (this.api.late) setTimeout(out, 0);
    else queueMicrotask(out);
  }
  output(timestamp: number): void {
    const f = new FakeFrame(timestamp);
    this.api.frames.push(f);
    this.init.output(f);
  }
  close(): void {
    this.state = 'closed';
  }
}

class FakeApi {
  decoders: FakeDecoder[] = [];
  frames: FakeFrame[] = [];
  probes: VideoDecoderConfig[] = [];
  /** Whether each decode gives its picture at once. */
  outputs = true;
  /** The frames each decoder holds before it gives one out (its lag). */
  hold = 0;
  /** Whether pictures come in a later task, as WebCodecs' do, rather than a microtask. */
  late = false;
  supported = (c: VideoDecoderConfig): boolean => c.hardwareAcceleration === 'prefer-hardware';
  isConfigSupported = async (c: VideoDecoderConfig) => {
    this.probes.push(c);
    return { supported: this.supported(c) };
  };
  create = (init: FakeDecoder['init']) => {
    const d = new FakeDecoder(init, this);
    this.decoders.push(d);
    return d;
  };
  chunk = (init: Chunk) => init;
}

/** The compositor's calls that matter here. */
class FakeGl {
  drawn: { surface: number; timestamp: number; rects: R[] }[] = [];
  calls: string[] = [];
  renderer = 'fake';
  reset = () => void this.calls.push('reset');
  output = () => {};
  create = (s: number) => void this.calls.push(`create ${s}`);
  delete = (s: number) => void this.calls.push(`delete ${s}`);
  place = () => {};
  fill = () => {};
  copy = () => {};
  store = () => {};
  paste = () => {};
  evict = () => {};
  upload = () => {};
  uploadTiles = () => {};
  present = () => {};
  composite = () => null;
  drawVideo = (surface: number, frame: VideoFrame, rects: R[]) => {
    const f = frame as unknown as FakeFrame;
    assert.equal(f.closed, false, 'a frame is drawn before it closes');
    this.drawn.push({ surface, timestamp: f.timestamp, rects });
  };
}

const pool = {
  size: 0,
  forget() {},
  epoch() {},
  delete() {},
  begin() {},
  end() {},
  decode() {
    throw new Error('no Progressive here');
  },
} as unknown as Pool;

function setUp() {
  const api = new FakeApi();
  const gl = new FakeGl();
  const events = { lost: [] as string[], invalid: [] as string[], presented: [] as number[] };
  const hooks: Hooks = {
    presented: (frame) => void events.presented.push(frame),
    invalid: (reason) => void events.invalid.push(reason),
    lost: (reason) => void events.lost.push(reason),
  };
  const pt = new Passthrough(gl as unknown as Gl, pool, hooks, api as unknown as DecoderApi<VideoFrame>);
  pt.begin(hooks);
  return { api, gl, events, pt, hooks };
}

let frameNumber = 0;

/** An epoch of `size` with each surface placed at the origin. */
function epoch(pt: Passthrough, n: number, surfaces: number[], size: [number, number] = [1024, 768]): void {
  const messages: DisplayMessage[] = [
    { type: 'Epoch', epoch: n, reason: n === 1 ? 'start' : 'reset' },
    { type: 'Layout', width: size[0], height: size[1] },
  ];
  for (const s of surfaces) {
    messages.push({ type: 'CreateSurface', surface: s, width: size[0], height: size[1] });
    messages.push({ type: 'MapSurfaceToOutput', surface: s, x: 0, y: 0 });
  }
  for (const m of messages) pt.apply(m);
}

function codec(surface: number, c: number, payload: Uint8Array): DisplayMessage {
  return { type: 'Codec', surface, codec: c, x: 0, y: 0, width: 1024, height: 768, payload };
}

/** One frame of `messages`. */
function frame(pt: Passthrough, ...messages: DisplayMessage[]): void {
  frameNumber += 1;
  pt.apply({ type: 'FrameBegin', frame: frameNumber });
  for (const m of messages) pt.apply(m);
  pt.apply({ type: 'FrameEnd', frame: frameNumber });
}

/** Lets the probes, chunks and outputs run. */
const settle = () => new Promise((r) => setTimeout(r, 10));

test("an AVC444 payload's views go to its surface's one decoder in stream order, and only the main view is drawn", async () => {
  const { api, gl, events, pt } = setUp();
  epoch(pt, 1, [1]);
  const half: R[] = [[0, 0, 512, 768]];
  const whole: R[] = [[0, 0, 1024, 768]];
  frame(pt, codec(1, 9, lc0(stream(half, KEY), stream(whole, KEY))));
  frame(pt, codec(1, 8, lc0(stream([[8, 8, 16, 16]], DELTA), stream(whole, DELTA))));
  // AVC420 on the same surface: the same decoder.
  frame(pt, codec(1, 7, stream([[32, 32, 64, 48]], DELTA)));
  await settle();
  await pt.idle();
  assert.deepEqual(events.invalid, []);
  assert.deepEqual(events.lost, []);
  assert.equal(api.decoders.length, 1, 'one decoder for the surface');
  const d = api.decoders[0]!;
  assert.deepEqual(
    d.chunks.map((c) => [c.timestamp, c.type]),
    [
      [1, 'key'],
      [2, 'key'],
      [3, 'delta'],
      [4, 'delta'],
      [5, 'delta'],
    ],
  );
  assert.deepEqual([...d.chunks[0]!.data], [...KEY]);
  // Only the main views' pictures are drawn, at their own rects; the auxiliary ones never.
  assert.deepEqual(gl.drawn, [
    { surface: 1, timestamp: 1, rects: half },
    { surface: 1, timestamp: 3, rects: [[8, 8, 16, 16]] },
    { surface: 1, timestamp: 5, rects: [[32, 32, 64, 48]] },
  ]);
  // Every frame is closed: the main ones once drawn, the auxiliary ones at once.
  assert.equal(api.frames.length, 5);
  assert.ok(api.frames.every((f) => f.closed));
  // Fast-forward: the last of the frames that were waiting is presented.
  assert.equal(events.presented.at(-1), frameNumber);
  const s = pt.stats();
  assert.deepEqual(
    { ...s.h264, decode_ms: s.h264.decode_ms.n },
    {
      decoders: 1,
      views: 5,
      main: 3,
      aux: 2,
      lag_max: 0,
      decode_ms: 5,
      codec: 'avc1.42c01f',
      acceleration: 'prefer-hardware',
      timeouts: 0,
    },
  );
  assert.deepEqual(s.codecs, { avc444v2: 1, avc444: 1, avc420: 1 });

  // A frame presents only once its pictures are drawn: with outputs held, nothing presents.
  api.outputs = false;
  const presented = events.presented.length;
  frame(pt, codec(1, 7, stream(half, DELTA)));
  await settle();
  assert.equal(events.presented.length, presented, 'no present before the picture');
  // Two views waiting at once isn't lag: this decoder has given one frame out per frame
  // in, which the lag check's fewest keeps.
  frame(pt, codec(1, 7, stream(half, DELTA)));
  await settle();
  assert.equal(pt.stats().h264.lag_max, 0);
  d.output(6);
  d.output(7);
  await settle();
  await pt.idle();
  assert.equal(events.presented.length, presented + 1);
  assert.equal(events.presented.at(-1), frameNumber);
  assert.ok(api.frames.every((f) => f.closed));
  pt.begin(setUp().hooks);
});

test("a surface's decoder is configured from its SPS, for low latency, in the gateway's colour space", async () => {
  const { api, events, pt } = setUp();
  // Hardware isn't there: the probe falls back to no-preference, as V's does.
  api.supported = (c) => c.hardwareAcceleration === 'no-preference';
  epoch(pt, 1, [1]);
  frame(pt, codec(1, 7, stream([[0, 0, 1024, 768]], KEY)));
  await settle();
  await pt.idle();
  assert.deepEqual(
    api.probes.map((c) => c.hardwareAcceleration),
    ['prefer-hardware', 'no-preference'],
  );
  const d = api.decoders[0]!;
  assert.equal(d.configs.length, 1);
  const c = d.configs[0]!;
  assert.deepEqual(
    [c.codec, c.codedWidth, c.codedHeight, c.optimizeForLatency, c.hardwareAcceleration],
    ['avc1.42c01f', 1024, 768, true, 'no-preference'],
  );
  assert.equal(c.colorSpace, COLOR_SPACE, "V's colour space, shared");
  assert.deepEqual(COLOR_SPACE, { primaries: 'bt709', transfer: 'iec61966-2-1', matrix: 'bt709', fullRange: true });
  assert.deepEqual([pt.stats().h264.codec, pt.stats().h264.acceleration], ['avc1.42c01f', 'no-preference']);
  // An IDR with the same SPS: no new configuration. One whose SPS gives another codec string: the
  // same decoder, configured again before that chunk.
  frame(pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  frame(pt, codec(1, 7, stream([[0, 0, 16, 16]], au(SPS_L40, PPS, IDR))));
  frame(pt, codec(1, 7, stream([[0, 0, 16, 16]], DELTA)));
  await settle();
  await pt.idle();
  assert.equal(api.decoders.length, 1);
  assert.deepEqual(d.configs.map((x) => x.codec), ['avc1.42c01f', 'avc1.42c028']);
  assert.equal(pt.stats().h264.codec, 'avc1.42c028');
  assert.deepEqual(events.lost, []);

  // A surface's first view that isn't an IDR with its SPS and PPS breaks rule 8.
  const fresh = setUp();
  epoch(fresh.pt, 1, [1]);
  fresh.pt.apply({ type: 'FrameBegin', frame: ++frameNumber });
  for (const unit of [DELTA, au(IDR), au(PPS, IDR)]) {
    assert.throws(
      () => fresh.pt.apply(codec(1, 7, stream([[0, 0, 16, 16]], unit))),
      (e: unknown) => e instanceof DisplayError && e.rule === 8,
    );
  }
  // A payload that breaks rule 6's structure: a rect outside the surface.
  assert.throws(
    () => fresh.pt.apply(codec(1, 7, stream([[0, 0, 1025, 16]], KEY))),
    (e: unknown) => e instanceof DisplayError && e.rule === 6,
  );

  // No configuration is supported: the picture is lost, not a rule broken.
  const none = setUp();
  none.api.supported = () => false;
  epoch(none.pt, 1, [1]);
  frame(none.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  assert.equal(none.events.lost.length, 1);
  assert.match(none.events.lost[0]!, /no decoder configuration is supported for avc1\.42c01f at 1024x768/);
  assert.deepEqual(none.events.invalid, []);
});

test('a view with no picture within a second loses the picture', async () => {
  const { api, events, pt } = setUp();
  api.outputs = false;
  epoch(pt, 1, [1]);
  frame(pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  assert.deepEqual(events.lost, []);
  await new Promise((r) => setTimeout(r, H264_TIMEOUT_MS + 100));
  assert.equal(events.lost.length, 1, 'lost once');
  assert.match(events.lost[0]!, /no picture 1000 ms after its chunk/);
  assert.deepEqual(events.invalid, []);
  assert.equal(pt.stats().h264.timeouts, 1);
  assert.equal(pt.stats().h264.decoders, 0, 'every decoder closed');
  assert.equal(api.decoders[0]!.state, 'closed');
  // A late picture is closed, and draws nothing.
  api.decoders[0]!.output(1);
  assert.ok(api.frames.every((f) => f.closed));

  // The decoder's error callback (Chromium reclaiming it) loses the picture too.
  const r = setUp();
  epoch(r.pt, 1, [1]);
  frame(r.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  r.api.decoders[0]!.init.error(new DOMException('Codec reclaimed due to inactivity.', 'QuotaExceededError'));
  assert.equal(r.events.lost.length, 1);
  assert.match(r.events.lost[0]!, /QuotaExceededError/);
  // And so does the test hook's reclaim.
  const h = setUp();
  epoch(h.pt, 1, [1]);
  frame(h.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  h.pt.reclaimH264();
  assert.equal(h.events.lost.length, 1);
  assert.equal(h.api.decoders[0]!.state, 'closed');
});

test('an Epoch, a DeleteSurface and a new attachment close the decoders, and a continuing resume keeps them', async () => {
  const { api, gl, events, pt, hooks } = setUp();
  epoch(pt, 1, [1, 2]);
  frame(pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)), codec(2, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  await pt.idle();
  assert.equal(api.decoders.length, 2);
  assert.equal(pt.stats().h264.decoders, 2);

  // A DeleteSurface closes its surface's decoder, after the views before it are drawn.
  frame(pt, codec(2, 7, stream([[0, 0, 16, 16]], DELTA)), { type: 'DeleteSurface', surface: 2 });
  await settle();
  await pt.idle();
  assert.equal(api.decoders[1]!.state, 'closed');
  assert.equal(api.decoders[0]!.state, 'configured');
  assert.equal(pt.stats().h264.decoders, 1);
  assert.equal(gl.drawn.at(-1)!.surface, 2, "the deleted surface's last view was drawn first");
  // A surface made again with the same id starts a new stream: a P-slice first breaks rule 8.
  pt.apply({ type: 'CreateSurface', surface: 2, width: 1024, height: 768 });
  pt.apply({ type: 'FrameBegin', frame: ++frameNumber });
  assert.throws(
    () => pt.apply(codec(2, 7, stream([[0, 0, 16, 16]], DELTA))),
    (e: unknown) => e instanceof DisplayError && e.rule === 8,
  );

  // A continuing resume keeps the decoders: the worker begins no attachment, and the stream goes
  // on with P-slices on the same decoder.
  const again = setUp();
  epoch(again.pt, 1, [1]);
  frame(again.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  frame(again.pt, codec(1, 7, stream([[0, 0, 16, 16]], DELTA)));
  await settle();
  await again.pt.idle();
  assert.equal(again.api.decoders.length, 1);
  assert.equal(again.api.decoders[0]!.state, 'configured');
  assert.equal(again.api.decoders[0]!.chunks.length, 2);
  assert.deepEqual(again.events.invalid, []);

  // An Epoch closes every surface's decoder; the new epoch's first view must be an IDR again.
  epoch(again.pt, 2, [1]);
  await settle();
  await again.pt.idle();
  assert.equal(again.api.decoders[0]!.state, 'closed');
  assert.equal(again.pt.stats().h264.decoders, 0);
  again.pt.apply({ type: 'FrameBegin', frame: ++frameNumber });
  assert.throws(
    () => again.pt.apply(codec(1, 7, stream([[0, 0, 16, 16]], DELTA))),
    (e: unknown) => e instanceof DisplayError && e.rule === 8,
  );
  again.pt.apply(codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  again.pt.apply({ type: 'FrameEnd', frame: frameNumber });
  await settle();
  await again.pt.idle();
  assert.equal(again.api.decoders.length, 2, 'a new decoder for the new epoch');
  assert.equal(again.pt.stats().h264.decoders, 1);

  // A new attachment closes them all, and the counts start again.
  again.pt.begin(again.hooks);
  assert.equal(again.api.decoders[1]!.state, 'closed');
  assert.deepEqual({ decoders: again.pt.stats().h264.decoders, views: again.pt.stats().h264.views }, { decoders: 0, views: 0 });
  // Away closes them as well.
  epoch(again.pt, 3, [1]);
  frame(again.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  assert.equal(again.pt.closeH264(), 1);
  assert.equal(again.api.decoders[2]!.state, 'closed');
  assert.ok([...api.frames, ...again.api.frames].every((f) => f.closed), 'every frame closed');
  assert.deepEqual(events.lost, []);
  pt.begin(hooks);
});

test("an AVC444 payload's main picture is closed when its stream closes before the auxiliary view's", async () => {
  // The main view's output came, the auxiliary view's hadn't, and the stream closed.
  const closers: [string, (h: ReturnType<typeof setUp>) => void][] = [
    ['a new attachment', (h) => h.pt.begin(h.hooks)],
    ['away', (h) => void h.pt.closeH264()],
    ['a reclaimed decoder', (h) => h.pt.reclaimH264()],
  ];
  for (const [name, close] of closers) {
    const h = setUp();
    h.api.outputs = false;
    epoch(h.pt, 1, [1]);
    frame(h.pt, codec(1, 9, lc0(stream([[0, 0, 16, 16]], KEY), stream([[0, 0, 16, 16]], KEY))));
    await settle();
    const decoder = h.api.decoders[0]!;
    assert.equal(decoder.chunks.length, 2, `${name}: both views went to the decoder`);
    decoder.output(decoder.chunks[0]!.timestamp);
    await settle();
    close(h);
    await settle();
    await h.pt.idle();
    assert.equal(h.api.frames.length, 1, `${name}: only the main view gave a picture`);
    assert.ok(h.api.frames[0]!.closed, `${name}: the main view's frame is closed`);
    assert.deepEqual(h.gl.drawn, [], `${name}: nothing was drawn`);
    assert.deepEqual(h.events.invalid, [], `${name}: no rule broke`);
  }
});

test("a decoder's lag is the fewest later views its pictures waited for: bunched views read 0, a held frame 1", async () => {
  // Views that arrive together (a resume's replay, a busy worker) wait for each other's
  // pictures without the decoder lagging.
  const b = setUp();
  b.api.late = true;
  epoch(b.pt, 1, [1]);
  frame(b.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  for (let i = 0; i < 4; i++) frame(b.pt, codec(1, 7, stream([[0, 0, 16, 16]], DELTA)));
  await settle();
  await b.pt.idle();
  assert.equal(b.api.decoders[0]!.chunks.length, 5, 'every chunk went in before any picture came');
  assert.equal(b.pt.stats().h264.views, 5);
  assert.equal(b.pt.stats().h264.lag_max, 0);
  assert.deepEqual(b.events.lost, []);

  // A decoder that holds a frame gives each picture out only after the next view: lag 1.
  const h = setUp();
  h.api.hold = 1;
  epoch(h.pt, 1, [1]);
  frame(h.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  assert.equal(h.pt.stats().h264.views, 0, 'held');
  for (let i = 0; i < 3; i++) {
    frame(h.pt, codec(1, 7, stream([[0, 0, 16, 16]], DELTA)));
    await settle();
  }
  assert.equal(h.pt.stats().h264.views, 3);
  assert.equal(h.pt.stats().h264.lag_max, 1);
  // The attachment keeps a closed decoder's lag, and a new one starts again.
  assert.equal(h.pt.closeH264(), 1);
  assert.equal(h.pt.stats().h264.lag_max, 1);
  h.pt.begin(h.hooks);
  assert.equal(h.pt.stats().h264.lag_max, 0);
  assert.ok(h.api.frames.every((f) => f.closed));
});

test('away and a new attachment close every stream, one still configuring or detached by an Epoch too', async () => {
  // The worker's away: the layout drops when any stream was open (worker.ts).
  const away = (h: ReturnType<typeof setUp>): void => {
    if (h.pt.closeH264() > 0) h.pt.begin(h.hooks);
  };

  // Away during a surface's first configuration probe.
  const a = setUp();
  let release!: () => void;
  const held = new Promise<void>((r) => (release = r));
  const probe = a.api.isConfigSupported;
  a.api.isConfigSupported = async (c) => {
    await held;
    return probe(c);
  };
  epoch(a.pt, 1, [1]);
  frame(a.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  assert.equal(a.pt.closeH264(), 1, 'a stream whose decoder is still being made counts');
  a.pt.begin(a.hooks);
  release();
  await settle();
  await a.pt.idle();
  assert.equal(a.api.decoders.length, 0, 'no decoder made for a closed stream');
  assert.deepEqual(a.events.presented, [], 'no frame presented undrawn');
  assert.deepEqual(a.events.invalid, []);
  // The next Epoch starts again.
  epoch(a.pt, 2, [1]);
  frame(a.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
  await settle();
  await a.pt.idle();
  assert.equal(a.gl.drawn.length, 1);
  assert.deepEqual(a.events.invalid, []);

  // A stream an Epoch detached, its close queued behind a view still waiting.
  for (const [name, close] of [
    ['a new attachment', (h: ReturnType<typeof setUp>) => h.pt.begin(h.hooks)],
    ['away', away],
  ] as const) {
    const h = setUp();
    h.api.outputs = false;
    epoch(h.pt, 1, [1]);
    frame(h.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
    await settle();
    epoch(h.pt, 2, [1]);
    close(h);
    assert.equal(h.api.decoders[0]!.state, 'closed', `${name}: the detached decoder closed`);
    assert.equal(h.pt.stats().h264.decoders, 0, `${name}: none open`);
    // The new attachment's stream works, and the old view's watchdog is gone with it.
    h.api.outputs = true;
    epoch(h.pt, 1, [1]);
    frame(h.pt, codec(1, 7, stream([[0, 0, 16, 16]], KEY)));
    await settle();
    await h.pt.idle();
    await new Promise((r) => setTimeout(r, H264_TIMEOUT_MS + 100));
    assert.deepEqual(h.events.lost, [], `${name}: the old view's watchdog can't lose the new picture`);
    assert.deepEqual(h.events.invalid, []);
    assert.equal(h.gl.drawn.length, 1, `${name}: the new picture is drawn`);
    assert.ok(h.api.frames.every((f) => f.closed));
    h.pt.begin(h.hooks);
  }
});
