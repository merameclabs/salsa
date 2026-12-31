import assert from 'node:assert/strict';
import { test } from 'node:test';

import { DelayReport, type Item, MAX_GAPS, Receiver } from './receive.ts';

const p = (n: number) => Uint8Array.of(0xfc, n);

/** Each item as `seq`, `seq red` for one rebuilt from red, or `seq gap`. */
function shown(items: Item[]): string[] {
  return items.map((i) => (i.kind === 'gap' ? `${i.seq} gap` : i.recovered ? `${i.seq} red` : `${i.seq}`));
}

test("a lost frame is rebuilt from the next frame's red copy", () => {
  const r = new Receiver();
  assert.deepEqual(shown(r.receive(1, p(1))), ['1']);
  assert.deepEqual(shown(r.receive(2, p(2), p(1))), ['2']);
  // 3 is lost; 4 brings it as red.
  const items = r.receive(4, p(4), p(3));
  assert.deepEqual(shown(items), ['3 red', '4']);
  assert.deepEqual(items[0]?.kind === 'frame' && [...items[0].packet], [0xfc, 3]);
  assert.equal(r.recovered, 1);
  assert.equal(r.lost, 0);
  // 5 and 6 lost, 7 brings 6: 5 is a gap.
  assert.deepEqual(shown(r.receive(7, p(7), p(6))), ['5 gap', '6 red', '7']);
  assert.equal(r.lost, 1);
  // Without red (WSS never has it): gaps.
  assert.deepEqual(shown(r.receive(9, p(9))), ['8 gap', '9']);
  assert.equal(r.lost, 2);
  assert.equal(r.recovered, 2);
  // A long jump plays at most a second of gaps, and counts every one lost.
  const jump = r.receive(10 + 200, p(0));
  assert.equal(jump.filter((i) => i.kind === 'gap').length, MAX_GAPS);
  assert.equal(r.lost, 2 + 200);
});

test('late and duplicate frames are dropped, and each attachment starts afresh', () => {
  const r = new Receiver();
  r.receive(10, p(10));
  r.receive(11, p(11));
  // A duplicate, and a frame red already gave.
  assert.deepEqual(r.receive(11, p(11)), []);
  r.receive(13, p(13), p(12));
  assert.deepEqual(r.receive(12, p(12)), []);
  assert.equal(r.late, 2);
  // The first frame of an attachment sets E, whatever it is.
  r.begin();
  assert.deepEqual(shown(r.receive(3, p(3), p(2))), ['3']);
  assert.deepEqual(shown(r.receive(4, p(4), p(3))), ['4']);
  r.begin();
  assert.deepEqual(shown(r.receive(500, p(500))), ['500']);
  assert.equal(r.lost, 0);
});

test('the delay goes after the first frame, then on a 10 ms change, at most once a second', () => {
  const d = new DelayReport();
  assert.equal(d.update(85.4, 0), 85);
  // Small changes: nothing.
  assert.equal(d.update(94, 2000), null);
  // A change of 10, but within the second: nothing; after it: sent.
  assert.equal(d.update(96, 2100), 96);
  assert.equal(d.update(130, 2500), null);
  assert.equal(d.update(130, 3100), 130);
  assert.equal(d.last, 130);
  // Bounded as AudioDelay is.
  assert.equal(d.update(5000, 9000), 2000);
  assert.equal(d.update(-5, 10_000), 0);
  // A new attachment sends at once.
  d.begin();
  assert.equal(d.update(0, 10_100), 0);
});

test("a jump of any size is counted at once: the frame's seq is the wire's", () => {
  const r = new Receiver();
  r.begin();
  r.receive(0, Uint8Array.of(0));
  // As far as a varint goes: counted one by one, this never came back.
  const far = Number.MAX_SAFE_INTEGER - 1;
  const jump = r.receive(far, Uint8Array.of(1));
  assert.equal(jump.filter((i) => i.kind === 'gap').length, MAX_GAPS);
  assert.deepEqual(jump.at(-1), { kind: 'frame', seq: far, packet: Uint8Array.of(1), recovered: false });
  assert.equal(r.lost, far - 1);
});
