import assert from 'node:assert/strict';
import { describe, test } from 'node:test';

import {
  ByteWriter,
  type ControlMessage,
  DecodeError,
  FLAG_MORE,
  DatagramError,
  MAX_DATAGRAM,
  MAX_FRAME_PAYLOAD,
  MAX_MESSAGE_LEN,
  MessageWriter,
  Reassembler,
  decodeControl,
  decodeDatagram,
  decodeFrame,
  decodeFrames,
  decodeVarint,
  decodeVideo,
  encodeControl,
  encodeDatagram,
  encodeFrame,
  encodeMessageFrames,
  encodedMessageLength,
  encodeVarint,
  encodeVideo,
  fromHex,
  readMessage,
  toHex,
  uint,
  varintLength,
} from './index.ts';

function varintHex(v: number): string {
  const w = new ByteWriter();
  encodeVarint(v, w);
  return toHex(w.finish());
}

function code(fn: () => unknown): string {
  try {
    fn();
  } catch (e) {
    if (e instanceof DecodeError) return e.code;
    throw e;
  }
  return '(no error)';
}

// A small deterministic PRNG, so failures reproduce.
function rng(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
  };
}

describe('varint', () => {
  test('RFC 9000 examples', () => {
    assert.deepEqual(decodeVarint(fromHex('9d7f3e7d')), [494_878_333, 4]);
    assert.deepEqual(decodeVarint(fromHex('7bbd')), [15_293, 2]);
    assert.deepEqual(decodeVarint(fromHex('25')), [37, 1]);
    assert.deepEqual(decodeVarint(fromHex('4025')), [37, 2]);
  });

  test('boundaries use the shortest form', () => {
    for (const [v, len] of [
      [0, 1],
      [63, 1],
      [64, 2],
      [16_383, 2],
      [16_384, 4],
      [2 ** 30 - 1, 4],
      [2 ** 30, 8],
      [Number.MAX_SAFE_INTEGER, 8],
    ] as const) {
      assert.equal(varintLength(v), len, `${v}`);
      assert.equal(varintHex(v).length, len * 2, `${v}`);
      assert.deepEqual(decodeVarint(fromHex(varintHex(v))), [v, len], `${v}`);
    }
  });

  test('values above 2^53-1 are invalid_value in this port', () => {
    assert.equal(code(() => decodeVarint(fromHex('c020000000000000'))), 'invalid_value');
    assert.equal(code(() => decodeVarint(fromHex('ffffffffffffffff'))), 'invalid_value');
    assert.throws(() => varintLength(2 ** 53), RangeError);
    assert.throws(() => varintLength(-1), RangeError);
    assert.throws(() => varintLength(1.5), RangeError);
  });

  test('truncated input', () => {
    for (const hex of ['', '40', '800000', 'c0000000000000']) {
      assert.equal(code(() => decodeVarint(fromHex(hex))), 'truncated', hex);
    }
  });

  test('random values round-trip', () => {
    const next = rng(1);
    for (let i = 0; i < 2000; i++) {
      const v = Math.floor(next() * 2 ** (1 + Math.floor(next() * 53)));
      assert.deepEqual(decodeVarint(fromHex(varintHex(v))), [v, varintLength(v)]);
    }
  });
});

describe('frames', () => {
  test('len is checked before the payload is read', () => {
    assert.equal(code(() => decodeFrame(fromHex('000080010001'))), 'frame_too_large');
  });

  test('a long message splits and reassembles', () => {
    const payload = new Uint8Array(MAX_FRAME_PAYLOAD * 2 + 10).map((_, i) => i % 251);
    const frames = decodeFrames(encodeMessageFrames(3, payload));
    assert.deepEqual(
      frames.map((f) => f.flags),
      [FLAG_MORE, FLAG_MORE, 0],
    );
    const r = new Reassembler();
    let whole: Uint8Array | null = null;
    for (const f of frames) whole = r.push(f);
    assert.deepEqual(whole, payload);
    assert.equal(r.isPartial(3), false);
  });

  test('an empty message is one empty frame', () => {
    assert.equal(toHex(encodeMessageFrames(0, new Uint8Array())), '000000');
  });

  test("a message's encoded length is what encodeMessageFrames writes", () => {
    for (const channel of [0, 7, 64, 16_384]) {
      for (const len of [0, 1, 63, 64, 999, 16_383, 16_384, 65_536, 65_537, 2 * 65_536, 200_000]) {
        const written = encodeMessageFrames(channel, new Uint8Array(len)).length;
        assert.equal(encodedMessageLength(channel, len), written, `channel ${channel}, ${len} bytes`);
      }
    }
  });

  test('reassembly enforces the channel limit and drops the message', () => {
    const r = new Reassembler();
    r.setLimit(0, 4);
    assert.equal(r.limit(0), 4);
    assert.equal(r.limit(9), MAX_MESSAGE_LEN);
    assert.equal(r.push({ channel: 0, flags: FLAG_MORE, payload: fromHex('010203') }), null);
    assert.equal(code(() => r.push({ channel: 0, flags: 0, payload: fromHex('0405') })), 'message_too_large');
    assert.equal(r.isPartial(0), false);
    assert.deepEqual(r.push({ channel: 0, flags: 0, payload: fromHex('01020304') }), fromHex('01020304'));
  });

  test('channels reassemble independently', () => {
    const r = new Reassembler();
    assert.equal(r.push({ channel: 1, flags: FLAG_MORE, payload: fromHex('61') }), null);
    assert.equal(r.push({ channel: 2, flags: FLAG_MORE, payload: fromHex('78') }), null);
    assert.deepEqual(r.push({ channel: 1, flags: 0, payload: fromHex('62') }), fromHex('6162'));
    assert.deepEqual(r.push({ channel: 2, flags: 0, payload: fromHex('79') }), fromHex('7879'));
  });

  test('random frame sequences round-trip', () => {
    const next = rng(2);
    for (let i = 0; i < 300; i++) {
      const frames = Array.from({ length: Math.floor(next() * 6) }, () => ({
        channel: Math.floor(next() * 2 ** (1 + Math.floor(next() * 40))),
        flags: next() < 0.5 ? FLAG_MORE : 0,
        payload: new Uint8Array(Math.floor(next() * 200)).map(() => Math.floor(next() * 256)),
      }));
      const w = new ByteWriter();
      for (const f of frames) encodeFrame(f, w);
      assert.deepEqual(decodeFrames(w.finish()), frames);
    }
  });
});

describe('messages', () => {
  test('the writer rejects descending tags', () => {
    assert.throws(() => new MessageWriter(1).uint(2, 0).uint(1, 0), RangeError);
  });

  test('uint value rules', () => {
    assert.equal(uint(fromHex('4005')), 5);
    for (const hex of ['', '0500', '40']) assert.equal(code(() => uint(fromHex(hex))), 'invalid_value', hex);
  });

  test('a huge field len is truncated', () => {
    const [, fields] = readMessage(fromHex('0101bfffffff')) // tag 1, len 2^30-1;
    assert.equal(code(() => [...fields]), 'truncated');
  });

  test('random control messages round-trip', () => {
    const next = rng(3);
    const int = () => Math.floor(next() * 2 ** (1 + Math.floor(next() * 53)));
    const text = (max: number) =>
      Array.from({ length: Math.floor(next() * max) }, () => String.fromCodePoint(0x20 + Math.floor(next() * 0x500))).join(
        '',
      );
    for (let i = 0; i < 500; i++) {
      const pick = Math.floor(next() * 7);
      let m: ControlMessage;
      if (pick === 0) {
        m = { type: 'Hello', versions: [1, int()], client_mode: next() < 0.5 ? 'desktop' : 'lite' };
        if (next() < 0.5) m.user_agent = text(80);
        if (next() < 0.5) m.ticket = text(200);
        if (next() < 0.5) m.video_received = true;
      } else if (pick === 1) {
        m = { type: 'Welcome', version: int(), connection_id: text(30), server_version: text(10), heartbeat_ms: int() };
      } else if (pick === 2) {
        m = { type: 'Ping', nonce: int() };
      } else if (pick === 3) {
        m = { type: 'Pong', nonce: int() };
      } else if (pick === 4) {
        m = { type: 'Challenge', nonce: new Uint8Array(32).map(() => Math.floor(next() * 256)) };
      } else if (pick === 5) {
        m = { type: 'Proof', signature: new Uint8Array(64).map(() => Math.floor(next() * 256)) };
      } else {
        m = { type: 'Error', code: text(20) };
        if (next() < 0.5) m.message = text(100);
      }
      assert.deepEqual(decodeControl(encodeControl(m)), m);
    }
  });

  test('decoders never throw anything but DecodeError', () => {
    const next = rng(4);
    for (let i = 0; i < 3000; i++) {
      const bytes = new Uint8Array(Math.floor(next() * 40)).map(() => Math.floor(next() * 256));
      for (const fn of [() => decodeFrames(bytes), () => decodeControl(bytes)]) {
        try {
          fn();
        } catch (e) {
          assert.ok(e instanceof DecodeError, `${toHex(bytes)}: ${String(e)}`);
        }
      }
    }
  });
});

test('a datagram holds exactly one whole frame', () => {
  // One frame, flags 0, at most 1,000 bytes in all, nothing after it.
  assert.equal(MAX_DATAGRAM, 1000);
  const d = encodeDatagram(1, Uint8Array.of(1, 2, 3));
  assert.deepEqual([...d], [1, 0, 3, 1, 2, 3]);
  const frame = decodeDatagram(d);
  assert.deepEqual({ ...frame, payload: [...frame.payload] }, { channel: 1, flags: 0, payload: [1, 2, 3] });
  const refused = (bytes: Uint8Array, why: RegExp): void => {
    assert.throws(() => decodeDatagram(bytes), (e: unknown) => e instanceof DatagramError && why.test(e.message));
  };
  refused(d.subarray(0, 5), /truncated/);
  refused(Uint8Array.of(1, FLAG_MORE, 1, 9), /MORE/);
  refused(Uint8Array.of(1, 0x02, 1, 9), /reserved_flags/);
  refused(Uint8Array.of(...d, 0), /after the frame/);
  refused(Uint8Array.of(...d, ...d), /after the frame/);
  // Exactly 1,000 bytes is taken; 1,001 isn't. A 996-byte payload has a 4-byte header.
  const at = encodeDatagram(1, new Uint8Array(996));
  assert.equal(at.length, MAX_DATAGRAM);
  assert.equal(decodeDatagram(at).payload.length, 996);
  const over = encodeDatagram(1, new Uint8Array(997));
  assert.equal(over.length, MAX_DATAGRAM + 1);
  refused(over, /1001 bytes is over 1000/);
});

describe('agent-marks-on-the-watch: Marks', () => {
  test('it round trips, and each rule is refused', () => {
    const marks: ControlMessage = {
      type: 'Marks',
      screen: [1920, 1080],
      ids: [3, 7],
      kinds: ['circle', 'note'],
      rects: [100, 200, 80, 40, 1919, 1079, 0, 0],
      labels: ['Sign in', ''],
      texts: ['', 'Click <b>here</b>\nthen wait'],
    };
    assert.deepEqual(decodeControl(encodeControl(marks)), marks);
    const none = { ...marks, ids: [], kinds: [], rects: [], labels: [], texts: [] };
    assert.deepEqual(decodeControl(encodeControl(none as ControlMessage)), none);
    const bad = (edit: Record<string, unknown>): string =>
      code(() => decodeControl(encodeControl({ ...marks, ...edit } as ControlMessage)));
    assert.equal(bad({ screen: [1920] }), 'invalid_value');
    assert.equal(bad({ screen: [0, 1080] }), 'invalid_value');
    assert.equal(bad({ ids: [7, 3] }), 'invalid_value');
    assert.equal(bad({ ids: [0, 3] }), 'invalid_value');
    assert.equal(bad({ kinds: ['circle'] }), 'invalid_value');
    assert.equal(bad({ kinds: ['circle', 'arrow'] }), 'invalid_value');
    assert.equal(bad({ rects: [100, 200, 80, 40] }), 'invalid_value');
    assert.equal(bad({ rects: [1900, 200, 80, 40, 1919, 1079, 0, 0] }), 'invalid_value');
    assert.equal(bad({ rects: [100, 200, 0, 40, 1919, 1079, 0, 0] }), 'invalid_value');
    assert.equal(bad({ rects: [100, 200, 80, 40, 1919, 1079, 1, 1] }), 'invalid_value');
    assert.equal(bad({ texts: ['x', 'y'] }), 'invalid_value');
    assert.equal(bad({ texts: ['', ''] }), 'invalid_value');
    assert.equal(bad({ labels: ['a'.repeat(257), ''] }), 'invalid_value');
    const many = Array.from({ length: 17 }, (_, i) => i + 1);
    assert.equal(
      bad({ ids: many, kinds: many.map(() => 'point'), rects: many.flatMap(() => [0, 0, 0, 0]), labels: many.map(() => ''), texts: many.map(() => '') }),
      'invalid_value',
    );
  });
});

describe('Screen', () => {
  const screen = {
    type: 'Screen' as const,
    width: 512,
    height: 100,
    tiles: [[0, 0, 256, 100, 2], [256, 0, 256, 100, 3]] as [number, number, number, number, number][],
    data: fromHex('0102030405'),
  };

  test('it is its tiles inside the surface and their bytes', () => {
    assert.deepEqual(decodeVideo(encodeVideo(screen)), screen);
    const bad = (change: (s: typeof screen) => void): unknown => {
      const s = { ...screen, tiles: screen.tiles.map((t) => [...t] as (typeof screen.tiles)[number]) };
      change(s);
      try {
        decodeVideo(encodeVideo(s));
      } catch (e) {
        return e instanceof DecodeError ? e.code : e;
      }
      return null;
    };
    // A tile outside the surface, one with no side or no bytes, bytes that aren't the data's,
    // and no tile at all.
    assert.equal(bad((s) => (s.tiles[1]![0] = 257)), 'invalid_value');
    assert.equal(bad((s) => (s.tiles[0]![3] = 101)), 'invalid_value');
    assert.equal(bad((s) => (s.tiles[0]![2] = 0)), 'invalid_value');
    assert.equal(bad((s) => (s.tiles[0]![4] = 0)), 'invalid_value');
    assert.equal(bad((s) => (s.data = fromHex('010203040506'))), 'invalid_value');
    assert.equal(bad((s) => (s.tiles = [])), 'invalid_value');
  });
});

describe('Exact', () => {
  test('it says fresh in tag 6, and only when it is', () => {
    const exact = { type: 'Exact' as const, x: 8, y: 16, width: 4, height: 11, data: fromHex('8950') };
    const plain = encodeVideo(exact);
    const fresh = encodeVideo({ ...exact, fresh: true });
    assert.deepEqual(decodeVideo(plain), exact);
    assert.deepEqual(decodeVideo(fresh), { ...exact, fresh: true });
    // One that isn't fresh is the message it always was.
    assert.ok(fresh.length > plain.length);
    assert.deepEqual(fresh.subarray(0, plain.length), plain);
  });

  test('it says zstd in tag 7, and only when it is', () => {
    const exact = { type: 'Exact' as const, x: 8, y: 16, width: 4, height: 11, data: fromHex('28b52ffd'), fresh: true as const };
    const png = encodeVideo(exact);
    const zstd = encodeVideo({ ...exact, zstd: true });
    assert.deepEqual(decodeVideo(png), exact);
    assert.deepEqual(decodeVideo(zstd), { ...exact, zstd: true });
    // A PNG's is the message it always was.
    assert.ok(zstd.length > png.length);
    assert.deepEqual(zstd.subarray(0, png.length), png);
  });
});

describe('Still and Watchers', () => {
  test('both round trip, and each rule is refused with its code', () => {
    const still = {
      type: 'Still' as const,
      source: 42,
      width: 1280,
      height: 720,
      surface_width: 2560,
      surface_height: 1440,
      reason: 'join' as const,
      data: fromHex('ffd8ffd9'),
    };
    assert.deepEqual(decodeVideo(encodeVideo(still)), still);
    const bad = (edit: Partial<typeof still> | Record<string, unknown>): string =>
      code(() => decodeVideo(encodeVideo({ ...still, ...edit } as typeof still)));
    assert.equal(bad({ width: 0 }), 'invalid_value');
    assert.equal(bad({ width: 2561 }), 'invalid_value');
    assert.equal(bad({ surface_height: 8193 }), 'invalid_value');
    assert.equal(bad({ reason: 'thumbnail' }), 'invalid_value');
    assert.equal(bad({ data: new Uint8Array() }), 'invalid_value');

    const watchers: ControlMessage = {
      type: 'Watchers',
      count: 3,
      numbers: [1, 4],
      names: ['dev', 'Ann Lee'],
      roles: ['controller', 'viewer'],
      you: 4,
    };
    assert.deepEqual(decodeControl(encodeControl(watchers)), watchers);
    const badW = (edit: Record<string, unknown>): string =>
      code(() => decodeControl(encodeControl({ ...watchers, ...edit } as ControlMessage)));
    assert.equal(badW({ count: 0 }), 'invalid_value');
    assert.equal(badW({ numbers: [], names: [], roles: [] }), 'invalid_value');
    assert.equal(badW({ numbers: [4, 4] }), 'invalid_value');
    assert.equal(badW({ count: 1 }), 'invalid_value');
    assert.equal(badW({ names: ['dev'] }), 'invalid_value');
    assert.equal(badW({ names: ['dev', ''] }), 'invalid_value');
    assert.equal(badW({ names: ['dev', 'x'.repeat(257)] }), 'invalid_value');
    assert.equal(badW({ roles: ['controller', 'admin'] }), 'invalid_value');
    assert.equal(badW({ you: 2 }), 'invalid_value');
    const many = Array.from({ length: 65 }, (_, i) => i + 1);
    assert.equal(
      badW({ count: 100, numbers: many, names: many.map(() => 'n'), roles: many.map(() => 'viewer'), you: 1 }),
      'invalid_value',
    );
  });
});
