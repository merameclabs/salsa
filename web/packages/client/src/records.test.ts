import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type RecordEntry, RecordsError, RecordsReader, type Summary } from './records.ts';

const SUMMARY: Summary = {
  format: 1,
  recording: 's-0123456789abcdef01234567',
  kind: 'desktop',
  target: 'dev-vnc',
  principal: 'dev',
  started_at: '2026-11-15T12:00:00Z',
  duration_ms: 2345,
  state: 'complete',
  from_ms: 0,
  start_ms: 0,
  epochs_ms: [157],
  timeline: [
    { t_ms: 1, kind: 'call', call: 1, tool: 'session_open', status: 200 },
    { t_ms: 2, kind: 'call', call: 2, tool: 'act', status: null },
    { t_ms: 3, kind: 'mark', text: 'input resumed' },
  ],
  truncated: false,
};

function head(summary: unknown): Uint8Array {
  const json = new TextEncoder().encode(JSON.stringify(summary));
  const out = new Uint8Array(4 + json.length);
  new DataView(out.buffer).setUint32(0, json.length);
  out.set(json, 4);
  return out;
}

function record(t_us: number, kind: number, payload: Uint8Array): Uint8Array {
  const out = new Uint8Array(13 + payload.length);
  const v = new DataView(out.buffer);
  v.setUint32(0, Math.floor(t_us / 0x1_0000_0000));
  v.setUint32(4, t_us % 0x1_0000_0000);
  out[8] = kind;
  v.setUint32(9, payload.length);
  out.set(payload, 13);
  return out;
}

function concat(parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

const RECORDS: RecordEntry[] = [
  { t_us: 0, kind: 7, payload: new TextEncoder().encode('{"event":"opened"}') },
  { t_us: 157_000, kind: 32, payload: new Uint8Array([1, 1, 1, 1]) },
  { t_us: 157_100, kind: 33, payload: new Uint8Array([1, 1, 1, 0]) },
  { t_us: 2 ** 40 + 5, kind: 34, payload: new Uint8Array([2, 1, 1, 100, 2, 1, 100]) },
  { t_us: 2 ** 40 + 6, kind: 35, payload: new Uint8Array(1300).fill(7) },
];
const END = new Uint8Array(13);

function body(): Uint8Array {
  return concat([head(SUMMARY), ...RECORDS.map((r) => record(r.t_us, r.kind, r.payload)), END]);
}

/** Reads `bytes` in the given chunk sizes, cycling: the summary, the records, and the end. */
function read(bytes: Uint8Array, sizes: number[]): { reader: RecordsReader; records: RecordEntry[]; summaryAt: number } {
  const reader = new RecordsReader();
  const records: RecordEntry[] = [];
  let summaryAt = -1;
  let at = 0;
  for (let i = 0; at < bytes.length; i++) {
    const n = sizes[i % sizes.length]!;
    reader.push(bytes.subarray(at, at + n));
    at += n;
    if (summaryAt < 0 && reader.summary !== null) summaryAt = at;
    records.push(...reader.take());
  }
  return { reader, records, summaryAt };
}

test('the records stream reads in chunks split anywhere', () => {
  const bytes = body();
  for (const sizes of [[bytes.length], [1], [3, 7, 13], [4], [14, 1, 2], [4096]]) {
    const { reader, records } = read(bytes, sizes);
    assert.deepEqual(reader.summary, SUMMARY, `${sizes}`);
    assert.deepEqual(records, RECORDS, `${sizes}`);
    assert.equal(reader.ended, true);
    reader.finish();
    assert.equal(reader.bytes, bytes.length);
  }
  // The summary is there as soon as its bytes are, before any record.
  const { summaryAt } = read(bytes, [1]);
  assert.equal(summaryAt, head(SUMMARY).length);
  // A recording with no records: the summary, then the end.
  const empty = read(concat([head({ ...SUMMARY, epochs_ms: [], timeline: [] }), END]), [5]);
  assert.deepEqual(empty.records, []);
  assert.equal(empty.reader.ended, true);
});

function failure(f: () => void): string {
  try {
    f();
  } catch (e) {
    assert.ok(e instanceof RecordsError, String(e));
    return e.code;
  }
  assert.fail('no error');
}

test('a stream without its end is truncated, and bytes after the end are invalid', () => {
  const bytes = body();
  for (const cut of [0, 3, 10, head(SUMMARY).length, head(SUMMARY).length + 20, bytes.length - 1]) {
    const reader = new RecordsReader();
    reader.push(bytes.subarray(0, cut));
    assert.equal(failure(() => reader.finish()), 'truncated', `cut at ${cut}`);
  }
  // A byte after the end marker, in the same chunk or the next.
  const after = new RecordsReader();
  assert.equal(failure(() => after.push(concat([bytes, new Uint8Array([0])]))), 'invalid_records');
  const next = new RecordsReader();
  next.push(bytes);
  assert.equal(failure(() => next.push(new Uint8Array([9]))), 'invalid_records');
});

test('a bad summary or record head is invalid_records', () => {
  const bad = (bytes: Uint8Array) => failure(() => new RecordsReader().push(bytes));
  const summaryOf = (n: number) => {
    const b = new Uint8Array(4);
    new DataView(b.buffer).setUint32(0, n);
    return b;
  };
  // The summary's length, its JSON, its keys and their types.
  assert.equal(bad(summaryOf(1)), 'invalid_records');
  assert.equal(bad(summaryOf(4 * 1024 * 1024 + 1)), 'invalid_records');
  assert.equal(bad(concat([summaryOf(3), new TextEncoder().encode('{x}')])), 'invalid_records');
  assert.equal(bad(head([1, 2])), 'invalid_records');
  const { truncated: _, ...missing } = SUMMARY;
  assert.equal(bad(head(missing)), 'invalid_records');
  const { format, ...rest } = SUMMARY;
  assert.equal(bad(head({ ...rest, format })), 'invalid_records', 'keys out of order');
  assert.equal(bad(head({ ...SUMMARY, format: 2 })), 'invalid_records');
  assert.equal(bad(head({ ...SUMMARY, duration_ms: -1 })), 'invalid_records');
  assert.equal(bad(head({ ...SUMMARY, epochs_ms: ['1'] })), 'invalid_records');
  assert.equal(bad(head({ ...SUMMARY, timeline: [{ t_ms: 1, kind: 'call', call: 1 }] })), 'invalid_records');
  // A record head: kind 0 that isn't the end marker, a payload over 1,048,640 bytes.
  const h = head(SUMMARY);
  assert.equal(bad(concat([h, record(5, 0, new Uint8Array(0))])), 'invalid_records');
  assert.equal(bad(concat([h, record(0, 0, new Uint8Array(1))])), 'invalid_records');
  const huge = new Uint8Array(13);
  huge[8] = 32;
  new DataView(huge.buffer).setUint32(9, 1_048_641);
  assert.equal(bad(concat([h, huge])), 'invalid_records');
});
