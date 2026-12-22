import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  noPointer,
  playFeed,
  pointerAt,
  pointerShown,
  seekFeed,
  seekGoesOn,
  framedOnly,
  unsupported,
} from './playback.ts';
import { Kind, type RecordEntry } from '../records.ts';
import { CODEC_AVC420, CODEC_BITMAP, CODEC_NSCODEC, CODEC_PROGRESSIVE, CODEC_REMOTEFX, encodeCursor, encodeDisplay } from '../swp/index.ts';

const epoch = (n: number) => encodeDisplay({ type: 'Epoch', epoch: n, reason: 'start' });
const begin = (n: number) => encodeDisplay({ type: 'FrameBegin', frame: n });
const end = (n: number) => encodeDisplay({ type: 'FrameEnd', frame: n });
const create = encodeDisplay({ type: 'CreateSurface', surface: 1, width: 64, height: 48 });
const rect = (n: number) =>
  encodeDisplay({ type: 'Codec', surface: 1, codec: 1, x: 0, y: 0, width: 1, height: 1, payload: new Uint8Array([n]) });

const d = (t_us: number, payload: Uint8Array): RecordEntry => ({ t_us, kind: Kind.display, payload });
const lost = (t_us: number): RecordEntry => ({
  t_us,
  kind: Kind.lost,
  payload: new TextEncoder().encode('{"records":1,"bytes":9}'),
});

test('a seek behind the position, or past an Epoch, asks again; one ahead within the epoch goes on', () => {
  const epochs = [157, 40_000, 90_000];
  // From a whole stream (start 0, its first Epoch at 157).
  assert.equal(seekGoesOn(1000, 5000, 0, epochs), true);
  assert.equal(seekGoesOn(1000, 1000, 0, epochs), true);
  assert.equal(seekGoesOn(1000, 999, 0, epochs), false, 'behind');
  assert.equal(seekGoesOn(1000, 40_000, 0, epochs), false, 'onto a later Epoch');
  assert.equal(seekGoesOn(1000, 39_999, 0, epochs), true);
  assert.equal(seekGoesOn(40_000, 45_000, 0, epochs), true, "an Epoch at the position isn't in (position, T]");
  // Before the stream's first Epoch: that one doesn't count.
  assert.equal(seekGoesOn(0, 1000, 0, epochs), true);
  // A stream from 40,000: its first Epoch is 40,000.
  assert.equal(seekGoesOn(40_000, 80_000, 40_000, epochs), true);
  assert.equal(seekGoesOn(41_000, 95_000, 40_000, epochs), false);
  // No Epoch listed (a recording without frames, or a summary cut short): ahead goes on.
  assert.equal(seekGoesOn(10, 20, 0, []), true);
  assert.equal(seekGoesOn(20, 10, 0, []), false);
});

test('a seek feeds the display records up to the newest FrameEnd at or before it', () => {
  const records: RecordEntry[] = [
    { t_us: 0, kind: Kind.event, payload: new TextEncoder().encode('{"event":"opened"}') },
    d(100_000, epoch(1)),
    d(100_000, create),
    d(500_000, begin(1)),
    d(500_100, rect(1)),
    { t_us: 600_000, kind: Kind.pointer, payload: encodeCursor({ type: 'CursorPosition', x: 5, y: 6 }) },
    d(1_000_000, end(1)),
    d(1_500_000, begin(2)),
    d(1_500_100, rect(2)),
    d(2_000_000, end(2)),
    d(2_500_000, begin(3)),
    d(2_500_100, rect(3)),
  ];
  // Before the first FrameEnd: nothing.
  assert.deepEqual(seekFeed(records, 999_999, false), { payloads: [], taken: 0, lost: false, frame_us: null });
  // `t_us` ≤ T × 1000: at 1,000,000 the first frame, with what came before it.
  const first = seekFeed(records, 1_000_000, false);
  assert.deepEqual(first.payloads, [epoch(1), create, begin(1), rect(1), end(1)]);
  assert.equal(first.taken, 7);
  assert.equal(first.frame_us, 1_000_000);
  // A partial frame at T waits: at 2.6 s, up to the FrameEnd at 2 s.
  const later = seekFeed(records, 2_600_000, false);
  assert.equal(later.taken, 10);
  assert.equal(later.frame_us, 2_000_000);
  assert.deepEqual(later.payloads.slice(5), [begin(2), rect(2), end(2)]);
  // What waits is fed by playback once its time is passed.
  const rest = records.slice(later.taken);
  const played = playFeed(rest, 2_600_000, later.lost);
  assert.deepEqual(played.payloads, [begin(3), rect(3)]);
  assert.equal(played.taken, 2);
  assert.equal(playFeed(rest, 2_500_000, false).taken, 1);
});

test('display records after a lost record wait for the next Epoch', () => {
  const records: RecordEntry[] = [
    d(100, epoch(1)),
    d(100, create),
    d(200, begin(1)),
    d(300, end(1)),
    d(400, begin(2)),
    d(450, rect(2)),
    lost(500),
    d(600, rect(9)),
    d(700, end(2)),
    d(800, epoch(2)),
    d(800, create),
    d(900, begin(3)),
    d(1000, end(3)),
  ];
  // The lost stretch's FrameEnd doesn't count, and the open frame's records aren't fed.
  const before = seekFeed(records, 799, false);
  assert.deepEqual(before.payloads, [epoch(1), create, begin(1), end(1)]);
  assert.equal(before.frame_us, 300);
  assert.equal(before.lost, false);
  // Past the next Epoch's frame: it and what follows it.
  const after = seekFeed(records, 1000, false);
  assert.deepEqual(after.payloads.slice(4), [epoch(2), create, begin(3), end(3)]);
  assert.equal(after.lost, false);
  // Playback skips them too, and a lost stretch carries across batches.
  const a = playFeed(records, 650, false);
  assert.deepEqual(a.payloads, [epoch(1), create, begin(1), end(1), begin(2), rect(2)]);
  assert.equal(a.lost, true);
  const b = playFeed(records.slice(a.taken), 1000, a.lost);
  assert.deepEqual(b.payloads, [epoch(2), create, begin(3), end(3)]);
  assert.equal(b.lost, false);
  // A seek whose newest FrameEnd comes before a lost record leaves the lost record waiting.
  const cut = seekFeed(records, 650, false);
  assert.equal(cut.taken, 4);
  assert.equal(cut.lost, false);
});

test('the pointer and the cursor at a time are the newest records at or before it', () => {
  const shape = (w: number) =>
    encodeCursor({ type: 'CursorShape', width: w, height: w, hot_x: 0, hot_y: 0, pixels: new Uint8Array(w * w * 4) });
  const at = (x: number, y: number) => encodeCursor({ type: 'CursorPosition', x, y });
  const records: RecordEntry[] = [
    { t_us: 100, kind: Kind.cursor, payload: shape(2) },
    { t_us: 200, kind: Kind.pointer, payload: at(10, 20) },
    { t_us: 300, kind: Kind.cursor, payload: shape(3) },
    { t_us: 400, kind: Kind.pointer, payload: at(30, 40) },
    { t_us: 500, kind: Kind.cursor, payload: shape(0) },
    // A record of the wrong message, and one that doesn't decode, change nothing.
    { t_us: 600, kind: Kind.pointer, payload: shape(4) },
    { t_us: 700, kind: Kind.cursor, payload: new Uint8Array([0xff]) },
  ];
  assert.deepEqual(pointerAt(records, 99), noPointer());
  const first = pointerAt(records, 100);
  assert.equal(first.shape?.width, 2);
  assert.equal(first.at, null);
  assert.equal(pointerShown(first), false, 'no position yet');
  const second = pointerAt(records, 399);
  assert.equal(second.shape?.width, 3);
  assert.deepEqual(second.at, { x: 10, y: 20 });
  assert.equal(pointerShown(second), true);
  const last = pointerAt(records, 10_000);
  assert.deepEqual(last.at, { x: 30, y: 40 });
  assert.equal(last.shape?.width, 0);
  assert.equal(pointerShown(last), false, 'a 0 × 0 shape draws nothing');
  // A position with no shape draws the arrow; and the state carries from earlier records.
  const arrow = pointerAt([{ t_us: 1, kind: Kind.pointer, payload: at(1, 2) }], 1);
  assert.equal(arrow.shape, null);
  assert.equal(pointerShown(arrow), true);
  assert.deepEqual(pointerAt(records.slice(3), 450, second).shape?.width, 3);
});

test('a Layout without WebGL2 and the WASM codecs, or H.264 without a decoder, is unsupported', () => {
  const layout = encodeDisplay({ type: 'Layout', width: 1920, height: 1080 });
  const codec = (c: number) =>
    encodeDisplay({ type: 'Codec', surface: 1, codec: c, x: 0, y: 0, width: 16, height: 16, payload: new Uint8Array([1]) });
  const all = { webgl2: true, wasm: true, h264: true };
  assert.equal(unsupported(layout, all), false);
  assert.equal(unsupported(layout, { ...all, webgl2: false }), true);
  assert.equal(unsupported(layout, { ...all, wasm: false }), true);
  assert.equal(unsupported(layout, { ...all, h264: false }), false);
  assert.equal(unsupported(codec(CODEC_AVC420), { ...all, h264: false }), true);
  assert.equal(unsupported(codec(CODEC_AVC420), all), false);
  assert.equal(unsupported(codec(CODEC_PROGRESSIVE), { ...all, h264: false }), false);
  for (const m of [epoch(1), begin(1), create]) assert.equal(unsupported(m, { webgl2: false, wasm: false, h264: false }), false);
});

test("a legacy host's bitmap is for the recording's video alone", () => {
  const codec = (c: number) =>
    encodeDisplay({ type: 'Codec', surface: 1, codec: c, x: 0, y: 0, width: 16, height: 16, payload: new Uint8Array([1]) });
  for (const c of [CODEC_BITMAP, CODEC_REMOTEFX, CODEC_NSCODEC]) assert.equal(framedOnly(codec(c)), true);
  assert.equal(framedOnly(codec(CODEC_PROGRESSIVE)), false);
  for (const m of [epoch(1), begin(1), create]) assert.equal(framedOnly(m), false);
});
