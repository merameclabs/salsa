import assert from 'node:assert/strict';
import { test } from 'node:test';

import { CODEC_PLANAR, CODEC_UNCOMPRESSED, type DisplayMessage, MAX_JOINED } from '../swp/index.ts';
import { Joiner } from './join.ts';
import { DisplayError } from './model.ts';

const codec = (codec: number, payload: number[] | Uint8Array): DisplayMessage => ({
  type: 'Codec',
  surface: 1,
  codec,
  x: 0,
  y: 0,
  width: 1,
  height: 1,
  payload: Uint8Array.from(payload),
});
const part = (codec: number, payload: number[] | Uint8Array): DisplayMessage => ({ type: 'CodecPart', codec, payload: Uint8Array.from(payload) });

test('parts join, in order, to the Codec after them; other messages pass as they came', () => {
  const j = new Joiner();
  const fill: DisplayMessage = { type: 'FrameBegin', frame: 1 };
  assert.equal(j.join(fill), fill);
  assert.equal(j.join(part(CODEC_PLANAR, [1, 2])), null);
  assert.equal(j.join(part(CODEC_PLANAR, [3])), null);
  assert.deepEqual(j.join(codec(CODEC_PLANAR, [4, 5])), codec(CODEC_PLANAR, [1, 2, 3, 4, 5]));
  // A Codec without parts is the one that came.
  const alone = codec(CODEC_PLANAR, [9]);
  assert.equal(j.join(alone), alone);
});

test('rule 9: a part followed by anything but a part or a Codec of its codec, or over 16 MiB', () => {
  const rule9 = (fn: () => unknown) => assert.throws(fn, (e) => e instanceof DisplayError && e.rule === 9);
  for (const after of [
    { type: 'FrameEnd', frame: 1 } as DisplayMessage,
    codec(CODEC_UNCOMPRESSED, [1]),
    part(CODEC_UNCOMPRESSED, [1]),
  ]) {
    const j = new Joiner();
    j.join(part(CODEC_PLANAR, [1]));
    rule9(() => j.join(after));
  }
  const j = new Joiner();
  const mib = new Uint8Array(1024 * 1024);
  for (let i = 0; i < 15; i++) j.join(part(CODEC_PLANAR, mib));
  rule9(() => j.join(part(CODEC_PLANAR, mib)));
  const k = new Joiner();
  k.join(part(CODEC_PLANAR, new Uint8Array(MAX_JOINED - 1)));
  rule9(() => k.join(codec(CODEC_PLANAR, [1, 2])));
});
