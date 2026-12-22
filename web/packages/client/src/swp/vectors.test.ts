// The shared golden vectors in testdata/swp/vectors.json. The Rust reference runs the same cases
// (crates/salsa-proto/tests/golden_vectors.rs).

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import {
  ByteWriter,
  DecodeError,
  Reassembler,
  decodeFrames,
  decodeMessage,
  encodeFrame,
  encodeMessage,
  fromHex,
  toHex,
} from './index.ts';

interface VectorFrame {
  channel: number;
  flags: number;
  payload: string;
}

interface Vector {
  name: string;
  kind: 'frame' | 'message';
  hex: string;
  canonical_hex?: string;
  channel?: number;
  frames?: VectorFrame[];
  message?: Record<string, unknown>;
  error?: string;
}

const VECTORS = new URL('../../../../../testdata/swp/vectors.json', import.meta.url);
const { cases } = JSON.parse(readFileSync(VECTORS, 'utf8')) as { cases: Vector[] };

/** A decoded message as the vectors write it: *bytes* fields in hex. */
function messageJson(message: object): Record<string, unknown> {
  return Object.fromEntries(
    Object.entries(message).map(([k, v]) => [k, v instanceof Uint8Array ? toHex(v) : v]),
  );
}

function decodeErrorCode(fn: () => unknown): string {
  try {
    fn();
  } catch (e) {
    if (e instanceof DecodeError) return e.code;
    throw e;
  }
  return '(no error)';
}

test('the vector file has cases', () => {
  assert.ok(cases.length >= 25, `only ${cases.length} cases`);
});

for (const c of cases) {
  test(`${c.kind} vector ${c.name}`, () => {
    const input = fromHex(c.hex);
    const canonical = c.canonical_hex ?? c.hex;
    if (c.kind === 'frame') {
      if (c.error !== undefined) {
        assert.equal(decodeErrorCode(() => decodeFrames(input)), c.error);
        return;
      }
      const frames = decodeFrames(input);
      assert.deepEqual(
        frames.map((f) => ({ channel: f.channel, flags: f.flags, payload: toHex(f.payload) })),
        c.frames,
      );
      const out = new ByteWriter();
      for (const f of frames) encodeFrame(f, out);
      assert.equal(toHex(out.finish()), canonical);
      const r = new Reassembler();
      for (const f of frames) r.push(f);
      return;
    }
    assert.equal(typeof c.channel, 'number');
    const channel = c.channel!;
    if (c.error !== undefined) {
      assert.equal(decodeErrorCode(() => decodeMessage(channel, input)), c.error);
      return;
    }
    const decoded = decodeMessage(channel, input);
    assert.deepEqual(messageJson(decoded.message), c.message);
    assert.equal(toHex(encodeMessage(decoded)), canonical);
  });
}
