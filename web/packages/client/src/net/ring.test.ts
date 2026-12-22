import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Ring } from './ring.ts';

const bytes = (n: number, fill: number) => new Uint8Array(n).fill(fill);

test('ring records come back in order, byte for byte', () => {
  const ring = new Ring(Ring.buffer(1024));
  assert.equal(ring.push(1, new Uint8Array([1, 2, 3])), true);
  assert.equal(ring.push(2, new Uint8Array(0)), true);
  assert.equal(ring.push(3, bytes(100, 7)), true);
  assert.deepEqual(ring.drain(), [
    { seq: 1, payload: new Uint8Array([1, 2, 3]) },
    { seq: 2, payload: new Uint8Array(0) },
    { seq: 3, payload: bytes(100, 7) },
  ]);
  assert.deepEqual(ring.drain(), []);
});

test('ring records wrap around the end of the buffer', () => {
  const ring = new Ring(Ring.buffer(64));
  // Records of 28 and 16 bytes: the headers and payloads of later rounds cross the end.
  for (let round = 0; round < 50; round++) {
    const seq = round * 2;
    assert.equal(ring.push(seq, bytes(18, round)), true);
    assert.equal(ring.push(seq + 1, bytes(5, round + 100)), true);
    assert.deepEqual(ring.drain(), [
      { seq, payload: bytes(18, round) },
      { seq: seq + 1, payload: bytes(5, round + 100) },
    ]);
  }
});

test('a full ring refuses a record and keeps what it has', () => {
  const ring = new Ring(Ring.buffer(64));
  assert.equal(ring.push(1, bytes(32, 1)), true); // 40 of 64 bytes
  assert.equal(ring.push(2, bytes(17, 2)), false);
  assert.equal(ring.push(3, bytes(16, 3)), true);
  assert.equal(ring.push(4, new Uint8Array(0)), false);
  assert.deepEqual(ring.drain().map((r) => r.seq), [1, 3]);
  assert.equal(ring.push(5, bytes(56, 5)), true);
  assert.deepEqual(ring.drain(), [{ seq: 5, payload: bytes(56, 5) }]);
});

test('the ring asks for one wake until the reader drains it', () => {
  const writer = Ring.buffer(256);
  const [w, r] = [new Ring(writer), new Ring(writer)];
  w.push(1, bytes(1, 1));
  assert.equal(w.claimWake(), true);
  w.push(2, bytes(1, 2));
  assert.equal(w.claimWake(), false);
  assert.equal(r.drain().length, 2);
  w.push(3, bytes(1, 3));
  assert.equal(w.claimWake(), true);
});

test('a ring capacity is a power of two', () => {
  assert.throws(() => Ring.buffer(100), RangeError);
  assert.throws(() => Ring.buffer(4), RangeError);
});
